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
//! - UserPromptSubmit: a turn starts, running, after the held count is unset ([`Req::Prompt`]).
//! - SubagentStart: running, but an ask with a key waits for the agent that asked
//!   ([`Req::SubagentStart`], #1403).
//! - PreToolUse under `pre-tool` and PostToolUse under `post-tool`: running, and an ask with a key
//!   ends only on the asking agent's call, of the asked tool for PostToolUse ([`Req::PreTool`],
//!   [`Req::PostTool`], #1403, #1487, #1489).
//! - PermissionRequest under `needs-input`: needs-input after the ask ([`Req::Asked`]), which names
//!   the tool, for Bash its program alone ([`program`], #1330, #1334), and keys it by the asking
//!   agent and tool (#1403, #1487, #1489).
//! - PostToolUseFailure under `error`: PostToolUse's running, as a tool's failure is not the turn's
//!   (#1331), and nothing for a tool the person stopped with Esc (#1330).
//! - StopFailure under `error`: the turn's error with auto mode's account-auto ([`Req::Failed`],
//!   #1604), and nothing for a subagent's failed call, which fires it on the parent session and
//!   names that agent, or an `agent_id` the plain rule refuses (#1704).
//! - Stop under `sub-reconcile`: the turn's end. With a task in flight that holds the pane, a
//!   subagent, a shell, a monitor or a workflow, the turn ends and not the work, so only the two
//!   counts are written, with the ids of its shells and monitors when nothing else that may run
//!   is listed ([`Req::Held`], #310, #313, #1561, #1565). With none, done with auto mode's
//!   account-auto ([`Req::Stopped`], #1604). The count and the ids are [`subs::held`]'s.
//! - SessionStart under `session`: a new session, off with the review marks and the counts dropped
//!   ([`Req::Off`]), for a `source` of startup, resume or clear, the matcher of the off line it took
//!   over (#157, #2112). fork and compact keep the pane's state and its marks, and so does a source
//!   it does not name. Off deletes the buffer of a review queued for the pane, which its read names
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
use crate::hook::event::{Body, Event, HookEvent, Notification, PermissionRequest};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::session;
use crate::hook::subs::{self, plain_tool};
use crate::panestate::{Ask, Caller, End, Msg, Req, ask_text};
use serde_json::value::RawValue;

const STATE: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::FleetOpts), Cap::State(Scope::Board)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::TeammateIdle, matcher: None, caps: STATE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: STATE },
    Grant { event: Event::SubagentStart, matcher: None, caps: STATE },
    Grant { event: Event::PreToolUse, matcher: None, caps: STATE },
    Grant { event: Event::PostToolUse, matcher: None, caps: STATE },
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

/// A SessionStart's and a SessionEnd's pane read: [`READ`]'s, with the buffer a review queued for
/// the pane waits in after the pane's id, which off deletes (#2112).
const OFF_READ: &str = "#{pane_id}\u{1f}#{@cockpit_review_queued}\u{1f}#{@cockpit_dir_before}";

/// A Notification's pane read: the pane's id, then 1 when the pane waits on needs-input with a
/// text, as agent-state's one read for a permission_prompt asked it (#1330), then
/// `@cockpit_bg_poll`, whose off marks no agent view (#174).
const NOTICE: &str = "#{pane_id}\u{1f}#{?#{&&:#{==:#{@panestate},needs-input},#{@panestate_msg}},1,0}\u{1f}#{@cockpit_bg_poll}";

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
            Body::TeammateIdle(_) => Req::Wake,
            Body::UserPromptSubmit(_) => Req::Prompt,
            Body::SubagentStart(_) => Req::SubagentStart,
            Body::PreToolUse(e) => Req::PreTool(e.caller.clone()),
            Body::PostToolUse(e) => post_tool(&e.caller, e.tool_name),
            Body::PermissionRequest(e) => Req::Asked(ask(e)),
            Body::PostToolUseFailure(e) if e.is_interrupt != Some(true) => post_tool(&e.caller, e.tool_name),
            Body::StopFailure(e) if e.caller == Caller::Main => Req::Failed(e.error == Some("rate_limit")),
            Body::Stop(e) => match subs::held(e) {
                h if h.held > 0 => Req::Held(h.subs, h.held, h.ids),
                _ => Req::Stopped,
            },
            Body::SessionStart(e) if matches!(e.source, Some("startup" | "resume" | "clear")) => Req::Off(queued()),
            Body::SessionEnd(e) => Req::Ended(end(e.reason, record), queued()),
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
/// agent_completed with none, which plans nothing when it marks nothing.
fn notice(e: &Notification, rest: &str) -> Option<Req> {
    let (keep, every) = rest.split_once('\u{1f}').unwrap_or((rest, ""));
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
        return Some(Req::Idle);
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

/// A tool call's end, a PostToolUse's or a failed tool's PostToolUseFailure: running, which ends a
/// waiting ask with a key only for `caller`'s call of the asked tool, named by [`plain_tool`] and
/// empty for a name it refuses (#1331, #1403, #1489).
fn post_tool(caller: &Caller, tool: Option<&str>) -> Req {
    Req::PostTool(caller.clone(), tool.and_then(plain_tool).unwrap_or_default().to_string())
}

/// The ask of a PermissionRequest: its tool by [`plain_tool`], none for a name it refuses, and the
/// text, the tool's name, or for Bash the word Bash, a colon and its [`program`] when it names one.
fn ask(e: &PermissionRequest) -> Option<Ask> {
    let tool = e.tool_name.and_then(plain_tool)?;
    let prog = if tool == "Bash" {
        program(e.tool_input.as_ref().and_then(|i| i.command))
    } else {
        None
    };
    Some(Ask {
        caller: e.caller.clone(),
        tool: tool.to_string(),
        text: prog.map_or_else(|| tool.to_string(), |p| format!("Bash: {p}")),
    })
}

/// The longest program name an ask's text keeps.
const PROGRAM_MAX: usize = 32;

/// The program a Bash call's command runs (#1330, #1334): its first word, path dropped, cut to
/// [`PROGRAM_MAX`] bytes, and only when that whole word is ASCII letters, digits and `._/+-`. A
/// word with `=`, a quote, `(`, `;` or `$` may carry a value, an argument or a path, which the
/// board shows to anyone at the screen, so it names none, and `FOO=1 git` names none either
/// (#1334). The command is read as written in the JSON, up to its first quote: an escaped newline,
/// tab or return is a blank, and any other escape leaves a backslash, which names no program.
fn program(command: Option<&RawValue>) -> Option<String> {
    let s = command?.get().strip_prefix('"')?;
    let s = &s[..s.find('"').unwrap_or(s.len())];
    let mut t = String::with_capacity(s.len());
    let mut cs = s.chars().peekable();
    while let Some(c) = cs.next() {
        if c == '\\' && cs.next_if(|n| matches!(n, 'n' | 't' | 'r')).is_some() {
            t.push(' ');
        } else {
            t.push(c);
        }
    }
    let w = t.trim_start_matches([' ', '\t']).split([' ', '\t']).next()?;
    if !w.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/+-".contains(&b)) {
        return None;
    }
    let w = w.rsplit('/').next()?;
    (!w.is_empty()).then(|| w[..w.len().min(PROGRAM_MAX)].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};

    /// The context in `pane`, its read answered as tmux answers it for the pane itself.
    fn cx(pane: Option<&'static str>) -> Ctx<'static> {
        Ctx {
            now: 0,
            us: 0,
            pane,
            config: None,
            said: pane.map(|_| "%1\n"),
            tmux_review: None,
            root: None,
            tmux: None,
            rewake_cap: "",
            sets: true,
            faulted: false,
            claude_pid: None,
        }
    }

    /// #2112: a TeammateIdle in a tmux pane plans the wake on it, and one out of a pane plans
    /// nothing, as no server is there to write on.
    #[test]
    fn a_teammate_idle_plans_the_wake_in_a_pane_and_nothing_out_of_one() {
        let ev = event::read(Verb::SubIdle, br#"{"session_id":"s1","agent_id":"a1"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&ev, &cx(Some("%1"))).expect("no fault").state, Some(Req::Wake));
        assert_eq!(PaneState.on(&ev, &cx(None)).expect("no fault").state, None);
    }

    /// #2112: a UserPromptSubmit through session plans the prompt's running and a SubagentStart
    /// through sub-start the one that keeps a keyed ask, each in a pane alone. A CwdChanged, which
    /// session also types, plans nothing, as no grant names it.
    #[test]
    fn a_prompt_and_a_subagent_start_each_plan_their_running_in_a_pane() {
        let prompt = event::read(Verb::Session, br#"{"session_id":"s1","hook_event_name":"UserPromptSubmit"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&prompt, &cx(Some("%1"))).expect("no fault").state, Some(Req::Prompt));
        assert_eq!(PaneState.on(&prompt, &cx(None)).expect("no fault").state, None);
        let start = event::read(Verb::SubStart, br#"{"session_id":"s1","agent_id":"a1"}"#).expect("the payload types");
        assert_eq!(
            PaneState.on(&start, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::SubagentStart)
        );
        let moved = event::read(Verb::Session, br#"{"session_id":"s1","hook_event_name":"CwdChanged"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&moved, &cx(Some("%1"))).expect("no fault").state, None);
    }

    /// #2112: a PreToolUse through `pre-tool` plans the tool call's running with the payload's caller,
    /// in a pane alone.
    #[test]
    fn a_pre_tool_use_plans_its_running_with_its_caller() {
        let pre = event::read(
            Verb::PreTool,
            br#"{"session_id":"s1","hook_event_name":"PreToolUse","agent_id":"a1"}"#,
        )
        .expect("the payload types");
        assert_eq!(
            PaneState.on(&pre, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::PreTool(Caller::Agent("a1".into())))
        );
        assert_eq!(PaneState.on(&pre, &cx(None)).expect("no fault").state, None);
    }

    /// #2112, #1489: a PostToolUse through `post-tool` plans the tool call's running with the
    /// payload's caller and its tool by the key's rule, in a pane alone: a tool name past 128 bytes
    /// names none.
    #[test]
    fn a_post_tool_use_plans_its_running_with_its_caller_and_tool() {
        let post = event::read(Verb::PostTool, br#"{"session_id":"s1","tool_name":"Bash"}"#).expect("the payload types");
        assert_eq!(
            PaneState.on(&post, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::PostTool(Caller::Main, "Bash".into()))
        );
        assert_eq!(PaneState.on(&post, &cx(None)).expect("no fault").state, None);
        let long = format!(r#"{{"session_id":"s1","tool_name":"{}"}}"#, "t".repeat(129));
        let past = event::read(Verb::PostTool, long.as_bytes()).expect("the payload types");
        assert_eq!(
            PaneState.on(&past, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::PostTool(Caller::Main, String::new()))
        );
    }

    /// #2112, #1331, #1604, #1704: `error` plans a failed tool's running as PostToolUse's, with its
    /// caller and tool, and nothing for a tool the person stopped with Esc. It plans a main
    /// thread's failed turn as Failed, with limit on its rate limit, and nothing for a subagent's
    /// or a refused id's. Each in a pane alone.
    #[test]
    fn error_plans_a_failed_tools_running_and_a_failed_turns_error() {
        let plan = |p: &str| {
            let ev = event::read(Verb::Error, p.as_bytes()).expect("the payload types");
            (
                PaneState.on(&ev, &cx(Some("%1"))).expect("no fault").state,
                PaneState.on(&ev, &cx(None)).expect("no fault").state,
            )
        };
        let tool = |i: &str| format!(r#"{{"hook_event_name":"PostToolUseFailure","agent_id":"a1","tool_name":"Bash","is_interrupt":{i}}}"#);
        assert_eq!(
            plan(&tool("false")),
            (Some(Req::PostTool(Caller::Agent("a1".into()), "Bash".into())), None)
        );
        assert_eq!(plan(&tool("true")), (None, None));
        let turn = |more: &str| format!(r#"{{"hook_event_name":"StopFailure"{more}}}"#);
        assert_eq!(plan(&turn(r#","error":"rate_limit""#)), (Some(Req::Failed(true)), None));
        assert_eq!(plan(&turn(r#","error":"server_error""#)), (Some(Req::Failed(false)), None));
        assert_eq!(plan(&turn(r#","agent_id":"a1","error":"rate_limit""#)), (None, None));
        assert_eq!(plan(&turn(r#","agent_id":"../a1""#)), (None, None));
    }

    /// #2112, #310, #1561: a Stop through `sub-reconcile` plans Held with its counts while a task
    /// that holds the pane is in flight, and Stopped with none, or a teammate alone, or no array.
    /// Each in a pane alone.
    #[test]
    fn a_stop_plans_held_with_its_counts_or_stopped() {
        let plan = |tasks: &str| {
            let p = format!(r#"{{"session_id":"s1","hook_event_name":"Stop","background_tasks":[{tasks}]}}"#);
            let ev = event::read(Verb::SubReconcile, p.as_bytes()).expect("the payload types");
            (
                PaneState.on(&ev, &cx(Some("%1"))).expect("no fault").state,
                PaneState.on(&ev, &cx(None)).expect("no fault").state,
            )
        };
        let sub = r#"{"id":"a1","type":"subagent"}"#;
        let shell = r#"{"id":"b1","type":"shell"}"#;
        let mate = r#"{"id":"t1","type":"teammate","description":"d"}"#;
        assert_eq!(plan(&format!("{sub},{shell},{mate}")), (Some(Req::Held(1, 2, String::new())), None));
        assert_eq!(plan(shell), (Some(Req::Held(0, 1, "b1".into())), None));
        assert_eq!(plan(mate), (Some(Req::Stopped), None));
        assert_eq!(plan(""), (Some(Req::Stopped), None));
        let none = event::read(Verb::SubReconcile, br#"{"hook_event_name":"Stop"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&none, &cx(Some("%1"))).expect("no fault").state, Some(Req::Stopped));
    }

    /// #2112, #157: a SessionStart through `session` plans off for a source of startup, resume or
    /// clear, in a pane alone, and nothing for fork, compact, another source, one that is no string,
    /// or none.
    #[test]
    fn a_session_start_plans_off_for_startup_resume_and_clear_alone() {
        let plan = |more: &str| {
            let p = format!(r#"{{"session_id":"s1","hook_event_name":"SessionStart"{more}}}"#);
            let ev = event::read(Verb::Session, p.as_bytes()).expect("the payload types");
            (
                PaneState.on(&ev, &cx(Some("%1"))).expect("no fault").state,
                PaneState.on(&ev, &cx(None)).expect("no fault").state,
            )
        };
        for s in ["startup", "resume", "clear"] {
            assert_eq!(plan(&format!(r#","source":"{s}""#)), (Some(Req::Off(None)), None), "{s}");
        }
        // #2112: off names the pane's queued review's buffer, or a drain's copy of it (#2817), and no
        // other value
        let p = br#"{"session_id":"s1","hook_event_name":"SessionStart","source":"clear"}"#;
        let ev = event::read(Verb::Session, p).expect("the payload types");
        for (said, want) in [
            ("%1\u{1f}cockpit-review-1\u{1f}=/d\n", Some("cockpit-review-1")),
            ("%1\u{1f}cockpit-review-1-drain-42\u{1f}\n", Some("cockpit-review-1-drain-42")),
            ("%1\u{1f}x\u{1f}\n", None),
        ] {
            let c = Ctx {
                said: Some(said),
                ..cx(Some("%1"))
            };
            assert_eq!(
                PaneState.on(&ev, &c).expect("no fault").state,
                Some(Req::Off(want.map(String::from))),
                "{said:?}"
            );
        }
        for more in [
            r#","source":"fork""#,
            r#","source":"compact""#,
            r#","source":"other""#,
            r#","source":7"#,
            "",
        ] {
            assert_eq!(plan(more), (None, None), "{more}");
        }
    }

    /// #2112, #323: a SessionEnd through `sub-end` plans Ended in a pane alone: the folder kept for
    /// clear and resume, else put back by the record the read carries, "=" and a folder, "=" alone,
    /// or none, for any other reason or none.
    #[test]
    fn a_session_end_plans_ended_by_its_reason_and_the_record() {
        let plan = |reason: &str, said: &'static str| {
            let p = format!(r#"{{"session_id":"s1","hook_event_name":"SessionEnd"{reason}}}"#);
            let ev = event::read(Verb::SubEnd, p.as_bytes()).expect("the payload types");
            let cx = Ctx {
                said: Some(said),
                ..cx(Some("%1"))
            };
            PaneState.on(&ev, &cx).map(|e| e.state)
        };
        for r in [r#","reason":"clear""#, r#","reason":"resume""#] {
            assert_eq!(plan(r, "%1\u{1f}\u{1f}=/d\n"), Ok(Some(Req::Ended(End::Keep, None))), "{r}");
        }
        for r in [r#","reason":"other""#, r#","reason":"logout""#, r#","reason":7"#, ""] {
            assert_eq!(
                plan(r, "%1\u{1f}\u{1f}=/d\n"),
                Ok(Some(Req::Ended(End::Back("/d".into()), None))),
                "{r}"
            );
            assert_eq!(plan(r, "%1\u{1f}\u{1f}=\n"), Ok(Some(Req::Ended(End::Bare, None))), "{r}");
            assert_eq!(plan(r, "%1\u{1f}\u{1f}\n"), Ok(Some(Req::Ended(End::Unrecorded, None))), "{r}");
        }
        // #2112: the end deletes the pane's queued review's buffer, named in the read before the record
        let q = Some("cockpit-review-1".to_string());
        assert_eq!(
            plan("", "%1\u{1f}cockpit-review-1\u{1f}=/d\n"),
            Ok(Some(Req::Ended(End::Back("/d".into()), q)))
        );
        let ev = event::read(Verb::SubEnd, br#"{"hook_event_name":"SessionEnd"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&ev, &cx(None)).map(|e| e.state), Ok(None));
    }

    /// #2112, #1330, #1403: a PermissionRequest through `needs-input` plans needs-input after its
    /// ask, in a pane alone: the tool, a Bash call's program in the text, and the caller that keys
    /// it. A tool past 128 bytes names no tool, so the ask has no key and no text.
    #[test]
    fn a_permission_request_plans_its_ask_in_a_pane() {
        let plan = |p: &str| {
            let ev = event::read(Verb::NeedsInput, p.as_bytes()).expect("the payload types");
            (
                PaneState.on(&ev, &cx(Some("%1"))).expect("no fault").state,
                PaneState.on(&ev, &cx(None)).expect("no fault").state,
            )
        };
        let asked = |caller, tool: &str, text: &str| {
            Some(Req::Asked(Some(Ask {
                caller,
                tool: tool.into(),
                text: text.into(),
            })))
        };
        let bash =
            r#"{"hook_event_name":"PermissionRequest","agent_id":"a1","tool_name":"Bash","tool_input":{"command":"git -C /x push"}}"#;
        assert_eq!(plan(bash), (asked(Caller::Agent("a1".into()), "Bash", "Bash: git"), None));
        let edit = r#"{"hook_event_name":"PermissionRequest","tool_name":"Edit","tool_input":{"command":"git"}}"#;
        assert_eq!(plan(edit), (asked(Caller::Main, "Edit", "Edit"), None));
        let long = format!(r#"{{"hook_event_name":"PermissionRequest","tool_name":"{}"}}"#, "t".repeat(129));
        assert_eq!(plan(&long), (Some(Req::Asked(None)), None));
    }

    /// #157, #1330, #2112: a Notification through `notify` plans by its type, and with none, or an
    /// empty one, by the payload's whole text, the idle text first, as agent-state planned it:
    /// needs-input with the message's raw text up to its first quote, unset for an empty one, kept
    /// for a permission_prompt alone on a pane that waits with a text, which a read with no wait field
    /// does not say, and idle. Any other type plans nothing, whatever its text, and so does a text with
    /// neither. The message is the payload's own member, never one inside another value, and so is
    /// the type (#2112's S3h-2). The agent view's relayed types mark the pane unless polling is off,
    /// agent_needs_input with needs-input and its text, and agent_completed with no state, which
    /// plans nothing with polling off. Out of a pane it plans nothing.
    #[test]
    fn a_notification_plans_by_its_type_or_with_none_its_whole_text() {
        let plan = |p: &str, said: &'static str| {
            let ev = event::read(Verb::Notify, p.as_bytes()).expect("the payload types");
            let c = Ctx {
                said: Some(said),
                ..cx(Some("%1"))
            };
            assert_eq!(PaneState.on(&ev, &cx(None)).expect("no fault").state, None, "{p}");
            PaneState.on(&ev, &c).expect("no fault").state
        };
        let typed = |t: &str, m: &str| format!(r#"{{"hook_event_name":"Notification","notification_type":"{t}","message":"{m}"}}"#);
        let set = |t: &str| Some(Req::Notice(Msg::Set(t.into())));
        let (waits, free, nowait) = ("%1\u{1f}1\u{1f}5\n", "%1\u{1f}0\u{1f}\n", "%1\u{1f}\n");
        let off = "%1\u{1f}0\u{1f}off\n";
        let relayed = |msg, view| Some(Req::Relayed { msg, view });
        for (p, said, want) in [
            (typed("agent_needs_input", "m"), free, relayed(Some(Msg::Set("m".into())), true)),
            (typed("agent_needs_input", "m"), nowait, relayed(Some(Msg::Set("m".into())), true)),
            (typed("agent_needs_input", ""), off, relayed(Some(Msg::Unset), false)),
            (typed("agent_completed", "m"), waits, relayed(None, true)),
            (typed("agent_completed", "m"), off, None),
            (
                r#"{"x":{"notification_type":"agent_completed"},"notification_type":"permission_prompt","message":"m"}"#.into(),
                free,
                set("m"),
            ),
            (
                typed("permission_prompt", "Claude needs your permission to use Bash"),
                free,
                set("Claude needs your permission to use Bash"),
            ),
            (typed("permission_prompt", "x"), waits, Some(Req::Notice(Msg::Kept))),
            (typed("permission_prompt", "x"), nowait, set("x")),
            (typed("elicitation_dialog", "y"), waits, set("y")),
            (typed("permission_prompt", ""), free, Some(Req::Notice(Msg::Unset))),
            (typed("idle_prompt", "Claude needs your permission"), free, Some(Req::Idle)),
            (typed("auth_success", "Claude needs your permission"), free, None),
            (typed("", "Claude is waiting for your input"), free, Some(Req::Idle)),
            (
                r#"{"message":"Claude needs your permission"}"#.into(),
                waits,
                set("Claude needs your permission"),
            ),
            (
                r#"{"reason":"Claude needs your permission","message":""}"#.into(),
                free,
                Some(Req::Notice(Msg::Unset)),
            ),
            (
                r#"{"message":"waiting for your input, needs your permission"}"#.into(),
                free,
                Some(Req::Idle),
            ),
            (r#"{"message":"unrelated"}"#.into(), free, None),
            (
                r#"{"notification_type":"permission_prompt","message":"a \"b\" c"}"#.into(),
                free,
                set("a \\"),
            ),
            (
                r#"{"x":{"message":"inner"},"message":"outer","notification_type":"permission_prompt"}"#.into(),
                free,
                set("outer"),
            ),
        ] {
            assert_eq!(plan(&p, said), want, "{p} {said:?}");
        }
    }

    /// #1330, #1334: a command names its program only by a first word of letters, digits and
    /// `._/+-`, its path dropped and cut to 32 bytes. An escaped newline, tab or return ends the
    /// word, and any other escape, a NAME=value, a quote or an expansion names none.
    #[test]
    fn a_command_names_its_program_by_its_whole_first_word() {
        let p = |c: &str| program(Some(&*RawValue::from_string(format!("\"{c}\"")).expect("a JSON string")));
        for (c, want) in [
            ("git status", Some("git")),
            ("  /usr/bin/git x", Some("git")),
            ("./run-me.sh", Some("run-me.sh")),
            (r"git\nstatus", Some("git")),
            (r"\tmake -j4", Some("make")),
            (r"git\rx", Some("git")),
            (r"\\git", None),
            (r#"\"git\" status"#, None),
            ("FOO=1 git", None),
            ("ls;cat f", None),
            ("$(cat k)", None),
            ("", None),
            ("dir/", None),
        ] {
            assert_eq!(p(c).as_deref(), want, "{c:?}");
        }
        assert_eq!(p(&"p".repeat(40)), Some("p".repeat(32)));
        assert_eq!(program(None), None);
        assert_eq!(program(Some(&*RawValue::from_string("7".into()).expect("a JSON number"))), None);
    }

    /// #2112, #2336: a pane that is gone answers its read with no id, and then the plugin plans
    /// nothing, with no fault, for each of its events. An answer with another pane's id, or no
    /// answer, plans nothing too.
    #[test]
    fn a_gone_pane_plans_nothing() {
        let evs = [
            event::read(Verb::SubIdle, br#"{"session_id":"s1","agent_id":"a1"}"#),
            event::read(Verb::Session, br#"{"session_id":"s1","hook_event_name":"UserPromptSubmit"}"#),
            event::read(Verb::SubStart, br#"{"session_id":"s1","agent_id":"a1"}"#),
            event::read(Verb::PreTool, br#"{"session_id":"s1","hook_event_name":"PreToolUse"}"#),
            event::read(Verb::PostTool, br#"{"session_id":"s1","hook_event_name":"PostToolUse"}"#),
            event::read(
                Verb::NeedsInput,
                br#"{"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash"}"#,
            ),
            event::read(Verb::Error, br#"{"session_id":"s1","hook_event_name":"PostToolUseFailure"}"#),
            event::read(Verb::Error, br#"{"session_id":"s1","hook_event_name":"StopFailure"}"#),
            event::read(Verb::SubReconcile, br#"{"session_id":"s1","hook_event_name":"Stop"}"#),
            event::read(
                Verb::Session,
                br#"{"session_id":"s1","hook_event_name":"SessionStart","source":"startup"}"#,
            ),
            event::read(Verb::SubEnd, br#"{"session_id":"s1","hook_event_name":"SessionEnd"}"#),
            event::read(Verb::Notify, br#"{"session_id":"s1","notification_type":"idle_prompt"}"#),
        ];
        for ev in evs.map(|e| e.expect("the payload types")) {
            for said in [Some("\n"), Some(""), Some("%2\n"), None] {
                let cx = Ctx { said, ..cx(Some("%1")) };
                assert_eq!(PaneState.on(&ev, &cx).expect("no fault").state, None, "{said:?}");
            }
        }
    }
}
