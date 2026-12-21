//! The payload a `sub-*` verb, `pre-tool`, `post-tool`, `needs-input`, `notify`, `session` or
//! `error` reads,
//! typed (#2119, #2112): the head every event carries, the session, the event's name and the prompt
//! so far, and one struct per event with the fields its verb reads. A sub verb, `pre-tool`,
//! `post-tool`, `needs-input` or `notify` picks the struct, and a payload that names another event is a fault
//! ([`HookEvent::agrees`], ruling 4 on #2119). `session` takes three events and `error` two, and
//! the payload's own name picks the struct ([`named`]): one that names none of them is a fault.
//!
//! serde derive fills each struct from the member walk ([`Members`]), never from the text, so a
//! payload the input cut (256 KB) keeps the members before the cut. [`Fields`] hands derive only
//! the fields a struct names, each the first member of that name ([`Members::get`]). A missing
//! field, one of another type and an id that is not plain each read as none, and the other
//! fields still read. A key with an escape in it names no field, as the walk reads keys as
//! written.
use super::Verb;
use super::subs::{Members, plain_id};
use crate::panestate::Caller;
use serde::Deserialize;
use serde::de::value::MapDeserializer;
use serde::de::{self, Deserializer, Visitor};
use serde::forward_to_deserialize_any;
use serde_json::value::RawValue;

/// A payload typed for one verb: the head every event carries, and the event's own struct.
#[derive(Debug)]
pub struct HookEvent<'a> {
    pub head: Head<'a>,
    pub body: Body<'a>,
}

/// The head's ids a sub verb reads: the session, the event the payload names, which
/// [`HookEvent::agrees`] compares with the verb's, and the prompt, which the trace line names
/// ([`super::trace`]).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Head<'a> {
    #[serde(borrow, deserialize_with = "id")]
    pub session_id: Option<&'a str>,
    #[serde(borrow, deserialize_with = "id")]
    pub hook_event_name: Option<&'a str>,
    #[serde(borrow, deserialize_with = "id")]
    pub prompt_id: Option<&'a str>,
}

/// The event's own fields, picked by the verb (ruling 4 on #2119).
#[derive(Debug)]
pub enum Body<'a> {
    SubagentStart(SubagentStart<'a>),
    SubagentStop(SubagentStop<'a>),
    TeammateIdle(TeammateIdle<'a>),
    PreToolUse(PreToolUse),
    PostToolUse(PostToolUse<'a>),
    PermissionRequest(PermissionRequest<'a>),
    PostToolUseFailure(PostToolUseFailure<'a>),
    StopFailure(StopFailure<'a>),
    Stop(Stop<'a>),
    SessionEnd(SessionEnd<'a>),
    SessionStart(SessionStart<'a>),
    UserPromptSubmit(UserPromptSubmit<'a>),
    CwdChanged(CwdChanged<'a>),
    Notification(Notification<'a>),
}

/// The hook event a payload is for, as Claude Code names it: one for each [`Body`], with no
/// fields. A plugin's grant names its event by it ([`super::plugin::Grant`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    SubagentStart,
    SubagentStop,
    TeammateIdle,
    PreToolUse,
    PostToolUse,
    PermissionRequest,
    PostToolUseFailure,
    StopFailure,
    Stop,
    SessionEnd,
    SessionStart,
    UserPromptSubmit,
    CwdChanged,
    Notification,
}

impl Event {
    /// The event's name as a payload's `hook_event_name` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Event::SubagentStart => "SubagentStart",
            Event::SubagentStop => "SubagentStop",
            Event::TeammateIdle => "TeammateIdle",
            Event::PreToolUse => "PreToolUse",
            Event::PostToolUse => "PostToolUse",
            Event::PermissionRequest => "PermissionRequest",
            Event::PostToolUseFailure => "PostToolUseFailure",
            Event::StopFailure => "StopFailure",
            Event::Stop => "Stop",
            Event::SessionEnd => "SessionEnd",
            Event::SessionStart => "SessionStart",
            Event::UserPromptSubmit => "UserPromptSubmit",
            Event::CwdChanged => "CwdChanged",
            Event::Notification => "Notification",
        }
    }
}

impl Body<'_> {
    /// The event this body is for.
    pub fn event(&self) -> Event {
        match self {
            Body::SubagentStart(_) => Event::SubagentStart,
            Body::SubagentStop(_) => Event::SubagentStop,
            Body::TeammateIdle(_) => Event::TeammateIdle,
            Body::PreToolUse(_) => Event::PreToolUse,
            Body::PostToolUse(_) => Event::PostToolUse,
            Body::PermissionRequest(_) => Event::PermissionRequest,
            Body::PostToolUseFailure(_) => Event::PostToolUseFailure,
            Body::StopFailure(_) => Event::StopFailure,
            Body::Stop(_) => Event::Stop,
            Body::SessionEnd(_) => Event::SessionEnd,
            Body::SessionStart(_) => Event::SessionStart,
            Body::UserPromptSubmit(_) => Event::UserPromptSubmit,
            Body::CwdChanged(_) => Event::CwdChanged,
            Body::Notification(_) => Event::Notification,
        }
    }
}

impl HookEvent<'_> {
    /// The tool a grant's matcher reads: PostToolUse's `tool_name`, none for any other event.
    pub fn tool(&self) -> Option<&str> {
        match &self.body {
            Body::PostToolUse(e) => e.tool_name,
            _ => None,
        }
    }

    /// Ruling 4 on #2119: the payload is for the verb's event. `Ok` when its `hook_event_name` is
    /// that event's name, or none: [`Head`] reads a name that is no plain id as none. A plain name
    /// of another event is the error, which names both.
    pub fn agrees(&self) -> Result<(), String> {
        let want = self.body.event().name();
        match self.head.hook_event_name {
            Some(got) if got != want => Err(format!("the payload's hook_event_name is {got}, not {want}")),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SubagentStart<'a> {
    #[serde(borrow, deserialize_with = "id")]
    pub agent_id: Option<&'a str>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SubagentStop<'a> {
    #[serde(borrow, deserialize_with = "id")]
    pub agent_id: Option<&'a str>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TeammateIdle<'a> {
    #[serde(borrow, deserialize_with = "id")]
    pub agent_id: Option<&'a str>,
}

/// PreToolUse, as `pre-tool` reads it: who calls the tool, which a waiting ask's key names (#1403).
/// The caller is read from the walk ([`caller`]), not by serde.
#[derive(Debug)]
pub struct PreToolUse {
    pub caller: Caller,
}

/// PostToolUse, as `post-tool` reads it: its tool, which a grant's matcher reads
/// ([`HookEvent::tool`]), who called it, its input, and on TaskStop what [`super::subs::taskstop`]
/// reads. The caller is read from the walk ([`caller`]), not by serde.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PostToolUse<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub tool_name: Option<&'a str>,
    #[serde(skip)]
    pub caller: Caller,
    #[serde(borrow, deserialize_with = "object")]
    pub tool_input: Option<ToolInput<'a>>,
    #[serde(borrow, deserialize_with = "object")]
    pub tool_response: Option<TaskStopResponse<'a>>,
}

/// A PostToolUse's `tool_input`: a TaskStop's task id, and the file a file tool wrote, `file_path`
/// or a NotebookEdit's `notebook_path`, each read as [`SessionStart`]'s folder is (#1658).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ToolInput<'a> {
    #[serde(borrow, deserialize_with = "id")]
    pub task_id: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub file_path: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub notebook_path: Option<&'a str>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TaskStopResponse<'a> {
    #[serde(borrow, deserialize_with = "id")]
    pub task_id: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub task_type: Option<&'a str>,
    #[serde(borrow)]
    pub command: Option<&'a RawValue>,
}

/// PermissionRequest, as `needs-input` reads it: the tool the person is asked to allow, who calls
/// it, which the ask's key names (#1403), and its input. The caller is read from the walk
/// ([`caller`]), not by serde.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PermissionRequest<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub tool_name: Option<&'a str>,
    #[serde(skip)]
    pub caller: Caller,
    #[serde(borrow, deserialize_with = "object")]
    pub tool_input: Option<AskInput<'a>>,
}

/// A PermissionRequest's `tool_input`: a Bash call's command, as its raw JSON value, which the
/// ask's program rule reads with its escapes as written (#1330, #1334).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AskInput<'a> {
    #[serde(borrow)]
    pub command: Option<&'a RawValue>,
}

/// PostToolUseFailure, as `error` reads it: the failed tool and its caller, as [`PostToolUse`]'s,
/// and whether the person stopped it with Esc, `is_interrupt`, a top-level member only (#1330).
/// The caller is read from the walk ([`caller`]), not by serde.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PostToolUseFailure<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub tool_name: Option<&'a str>,
    #[serde(skip)]
    pub caller: Caller,
    #[serde(deserialize_with = "lenient")]
    pub is_interrupt: Option<bool>,
}

/// StopFailure, as `error` reads it: who failed, the main thread or a subagent whose failed API
/// call fires it on the parent session (#1704), and its `error`, `rate_limit` for a turn that hit
/// its limit (#1604). The caller is read from the walk ([`caller`]), not by serde.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct StopFailure<'a> {
    #[serde(skip)]
    pub caller: Caller,
    #[serde(borrow, deserialize_with = "id")]
    pub error: Option<&'a str>,
}

/// Stop: the in-flight array as its raw text, for [`super::subs::set`]'s checks, whether the walk
/// broke inside it, and `stop_hook_active`, true when Claude Code sent the turn back for a Stop
/// hook's block, as /goal does: the review-gate plugin's rewake cap counts those (#52, #2112). A
/// value of another type reads as none. `broke` is no member: [`read`] sets it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Stop<'a> {
    #[serde(borrow)]
    pub background_tasks: Option<&'a RawValue>,
    #[serde(skip)]
    pub broke: bool,
    #[serde(deserialize_with = "lenient")]
    pub stop_hook_active: Option<bool>,
}

/// SessionEnd, as `sub-end` reads it: the `reason` the session ended for, by the id rule, as
/// [`SessionStart`]'s `source` is read. The pane-state plugin keeps the folder for `clear` and
/// `resume`, whose new session follows in the pane at once (#323, #2112).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionEnd<'a> {
    #[serde(borrow, deserialize_with = "id")]
    pub reason: Option<&'a str>,
}

/// SessionStart, as `session` reads it: the folder claude started in, its transcript, and the
/// `source` that started it. The folder and the path read as a borrowed str, so a string with an
/// escape in it reads as none: a folder is taken whole and as written, or not at all.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionStart<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub cwd: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub transcript_path: Option<&'a str>,
    #[serde(borrow, deserialize_with = "id")]
    pub source: Option<&'a str>,
}

/// UserPromptSubmit, as `session` reads it: the folder and the transcript, read as
/// [`SessionStart`] reads them.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UserPromptSubmit<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub cwd: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub transcript_path: Option<&'a str>,
}

/// CwdChanged, as `session` reads it: the folder, the one the agent moved to, and the
/// transcript, read as [`SessionStart`] reads them.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CwdChanged<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub cwd: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub new_cwd: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub transcript_path: Option<&'a str>,
}

/// Notification, as `notify` reads it (#157, #2112): its `notification_type`, as a whole JSON
/// string, its `message` as its raw JSON value, whose text up to its first quote the pane-state
/// plugin takes, as agent-state's json_str took it, and the payload's whole text, which the
/// plugin's match for a payload with no type reads, as agent-state matched it. `text` is no
/// member: [`read`] sets it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Notification<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub notification_type: Option<&'a str>,
    #[serde(borrow)]
    pub message: Option<&'a RawValue>,
    #[serde(skip)]
    pub text: &'a [u8],
}

/// The member list as serde reads it for one struct: the fields the struct names, each the first
/// member of that name ([`Members::get`]). So derive never meets a duplicate, and no member the
/// struct does not name is parsed again.
struct Fields<'m, 'a>(&'m Members<'a>);

impl<'de> Deserializer<'de> for Fields<'_, 'de> {
    type Error = serde_json::Error;

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let m = self.0;
        let mut map: MapDeserializer<'de, _, serde_json::Error> =
            MapDeserializer::new(fields.iter().filter_map(|f| m.get(f).map(|v| (*f, v))));
        let value = visitor.visit_map(&mut map)?;
        map.end()?;
        Ok(value)
    }

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom("a hook payload types only into a struct"))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map enum identifier ignored_any
    }
}

/// The one way a struct is filled: derive over [`Fields`].
fn typed<'a, T: Deserialize<'a>>(m: &Members<'a>) -> Result<T, serde_json::Error> {
    T::deserialize(Fields(m))
}

/// A value of another type reads as none.
fn lenient<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Ok(T::deserialize(d).ok())
}

/// A plain id, by [`plain_id`], or none.
fn id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<&'de str>, D::Error> {
    Ok(Option::<&'de RawValue>::deserialize(d).ok().flatten().and_then(plain_id))
}

/// A nested object read through the walk and [`typed`], so its first member of a name wins too.
/// None for a value that is no object.
fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    match Option::<&'de RawValue>::deserialize(d) {
        Ok(Some(v)) if v.get().starts_with('{') => typed(&Members::of(v.get().as_bytes())).map(Some).map_err(de::Error::custom),
        _ => Ok(None),
    }
}

/// The payload typed for `verb`: the walk once, then the head and the verb's struct from that one
/// list. `session`'s and `error`'s struct is the one its payload names ([`named`]). The error is
/// derive's, which the field readers above leave no way to reach, or [`named`]'s.
pub fn read(verb: Verb, payload: &[u8]) -> Result<HookEvent<'_>, String> {
    let m = Members::of(payload);
    let head: Head = typed(&m).map_err(fault)?;
    let body = match verb {
        Verb::SubStart => Body::SubagentStart(typed(&m).map_err(fault)?),
        Verb::SubStop => Body::SubagentStop(typed(&m).map_err(fault)?),
        Verb::SubIdle => Body::TeammateIdle(typed(&m).map_err(fault)?),
        Verb::SubReconcile => Body::Stop(Stop {
            broke: m.broke_at("background_tasks"),
            ..typed(&m).map_err(fault)?
        }),
        Verb::SubEnd => Body::SessionEnd(typed(&m).map_err(fault)?),
        Verb::Session => named(&m, &head, &SESSION)?,
        Verb::Error => named(&m, &head, &FAILURE)?,
        Verb::PreTool => Body::PreToolUse(PreToolUse { caller: caller(&m) }),
        Verb::PostTool => post(&m)?,
        Verb::NeedsInput => ask(&m)?,
        Verb::Notify => Body::Notification(Notification {
            text: payload,
            ..typed(&m).map_err(fault)?
        }),
    };
    Ok(HookEvent { head, body })
}

/// Derive's error, as the verb says it.
fn fault(e: serde_json::Error) -> String {
    format!("the payload does not type: {e}")
}

/// The events `session` types, each by its [`Event::name`], in the order its error names them.
const SESSION: [Event; 3] = [Event::SessionStart, Event::UserPromptSubmit, Event::CwdChanged];

/// The events `error` types, PostToolUseFailure and StopFailure, which both run `agent-state error`
/// (#1331, #2112), in the order its error names them.
const FAILURE: [Event; 2] = [Event::PostToolUseFailure, Event::StopFailure];

/// The struct of a verb that takes several events, `session` ([`SESSION`]) or `error`
/// ([`FAILURE`]): the one of `events` its `hook_event_name` names, from the walk `m` and its head.
/// A payload that names no event, or one that is no plain id ([`Head`]), or another event, is the
/// error: no event is guessed (#2112).
fn named<'a>(m: &Members<'a>, head: &Head<'a>, events: &[Event]) -> Result<Body<'a>, String> {
    Ok(match events.iter().copied().find(|e| head.hook_event_name == Some(e.name())) {
        Some(Event::SessionStart) => Body::SessionStart(typed(m).map_err(fault)?),
        Some(Event::UserPromptSubmit) => Body::UserPromptSubmit(typed(m).map_err(fault)?),
        Some(Event::CwdChanged) => Body::CwdChanged(typed(m).map_err(fault)?),
        Some(Event::PostToolUseFailure) => Body::PostToolUseFailure(PostToolUseFailure {
            caller: caller(m),
            ..typed(m).map_err(fault)?
        }),
        Some(Event::StopFailure) => Body::StopFailure(StopFailure {
            caller: caller(m),
            ..typed(m).map_err(fault)?
        }),
        _ => match (head.hook_event_name, m.get("hook_event_name")) {
            (Some(got), _) => {
                let names: Vec<&str> = events.iter().map(|e| e.name()).collect();
                let (last, rest) = names.split_last().expect("a verb types one event at least");
                return Err(format!("the payload's hook_event_name is {got}, not {} or {last}", rest.join(", ")));
            }
            (None, None) => return Err("the payload names no hook_event_name".into()),
            (None, Some(v)) if !v.get().starts_with('"') => return Err("the payload's hook_event_name is not a string".into()),
            (None, Some(_)) => return Err("the payload's hook_event_name names no event".into()),
        },
    })
}

/// The caller a tool event's payload names by its own `agent_id` (#1403, #1487): the main thread
/// with no such member, an agent for a plain id ([`plain_id`]), and refused for any other value,
/// null too, as the member's name alone says an agent called. The walk reads the payload's own
/// members alone, so a `tool_input` that holds an `agent_id` names no caller.
fn caller(m: &Members) -> Caller {
    match m.get("agent_id") {
        None => Caller::Main,
        Some(v) => plain_id(v).map_or(Caller::Refused, |a| Caller::Agent(a.to_string())),
    }
}

/// PostToolUse's struct from the walk `m`, with its caller. A payload the input cut inside
/// `tool_input` keeps that object's members before the cut ([`Members::cut_in`]), so a Write past
/// the input's bound still names its file, which comes before the content, as the shell's 4 KB
/// read of the payload's head named it (#1658).
fn post<'a>(m: &Members<'a>) -> Result<Body<'a>, String> {
    let mut e: PostToolUse = typed(m).map_err(fault)?;
    if e.tool_input.is_none()
        && let Some(t) = m.cut_in("tool_input")
    {
        e.tool_input = Some(typed(&Members::of(t)).map_err(fault)?);
    }
    e.caller = caller(m);
    Ok(Body::PostToolUse(e))
}

/// PermissionRequest's struct from the walk `m`, with its caller. A payload the input cut inside
/// `tool_input` keeps that object's members before the cut ([`Members::cut_in`]), as [`post`]
/// reads PostToolUse's.
fn ask<'a>(m: &Members<'a>) -> Result<Body<'a>, String> {
    let mut e: PermissionRequest = typed(m).map_err(fault)?;
    if e.tool_input.is_none()
        && let Some(t) = m.cut_in("tool_input")
    {
        e.tool_input = Some(typed(&Members::of(t)).map_err(fault)?);
    }
    e.caller = caller(m);
    Ok(Body::PermissionRequest(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(verb: Verb, p: &str) -> HookEvent<'_> {
        read(verb, p.as_bytes()).expect("the typed read returns no error")
    }

    fn agent<'a>(e: &HookEvent<'a>) -> Option<&'a str> {
        match &e.body {
            Body::SubagentStart(s) => s.agent_id,
            Body::SubagentStop(s) => s.agent_id,
            Body::TeammateIdle(s) => s.agent_id,
            _ => None,
        }
    }

    /// #52, #2112: a Stop's `stop_hook_active` is read as the bool it holds, and a value of another
    /// type, or none, reads as none.
    #[test]
    fn a_stops_stop_hook_active_is_its_bool_or_none() {
        let active = |v: &str| {
            let p = format!(r#"{{"hook_event_name":"Stop","session_id":"s1"{v}}}"#);
            match ev(Verb::SubReconcile, &p).body {
                Body::Stop(s) => s.stop_hook_active,
                b => panic!("not a Stop: {b:?}"),
            }
        };
        assert_eq!(active(r#","stop_hook_active":true"#), Some(true));
        assert_eq!(active(r#","stop_hook_active":false"#), Some(false));
        assert_eq!(active(r#","stop_hook_active":"true""#), None);
        assert_eq!(active(""), None);
    }

    /// Each recorded payload in tests/fixtures/hook-payloads whose event a sub verb takes.
    #[test]
    fn each_recorded_payload_a_sub_verb_takes_types_into_its_struct() {
        let stops = [
            (
                include_str!("../../../tests/fixtures/hook-payloads/stop-empty.json"),
                "3fd5f063-a82e-4ed9-9645-b1d2864fe1a3",
            ),
            (
                include_str!("../../../tests/fixtures/hook-payloads/stop-monitor-running.json"),
                "037a610e-401d-4d7d-8068-66b952f55636",
            ),
            (
                include_str!("../../../tests/fixtures/hook-payloads/stop-shell-of-subagent.json"),
                "f8afc435-9578-4430-87d7-9dba17c5ae54",
            ),
            (
                include_str!("../../../tests/fixtures/hook-payloads/stop-shell-running-code-mode.json"),
                "6907fb6e-e1a9-4a23-9c18-f540e992d32e",
            ),
            (
                include_str!("../../../tests/fixtures/hook-payloads/stop-shell-running.json"),
                "3fd5f063-a82e-4ed9-9645-b1d2864fe1a3",
            ),
            (
                include_str!("../../../tests/fixtures/hook-payloads/stop-subagent-running.json"),
                "f8afc435-9578-4430-87d7-9dba17c5ae54",
            ),
        ];
        for (p, sid) in stops {
            let e = ev(Verb::SubReconcile, p);
            assert_eq!(e.head.session_id, Some(sid));
            assert!(
                matches!(
                    e.body,
                    Body::Stop(Stop {
                        background_tasks: Some(_),
                        broke: false,
                        ..
                    })
                ),
                "{sid}"
            );
        }
        let e = ev(Verb::SubEnd, include_str!("../../../tests/fixtures/hook-payloads/session-end.json"));
        assert_eq!(e.head.session_id, Some("6907fb6e-e1a9-4a23-9c18-f540e992d32e"));
        assert!(matches!(
            e.body,
            Body::SessionEnd(SessionEnd {
                reason: Some("prompt_input_exit")
            })
        ));
        let e = ev(
            Verb::PostTool,
            include_str!("../../../tests/fixtures/hook-payloads/post-tool-bash-background.json"),
        );
        assert_eq!(e.head.session_id, Some("3fd5f063-a82e-4ed9-9645-b1d2864fe1a3"));
        let Body::PostToolUse(t) = e.body else {
            panic!("not a PostToolUse")
        };
        assert_eq!(t.tool_name, Some("Bash"));
        let e = ev(
            Verb::PreTool,
            include_str!("../../../tests/fixtures/hook-payloads/pre-tool-bash-background.json"),
        );
        assert!(matches!(e.body, Body::PreToolUse(_)), "{e:?}");
        assert_eq!(e.agrees(), Ok(()));
        let e = ev(
            Verb::NeedsInput,
            include_str!("../../../tests/fixtures/hook-payloads/permission-request.json"),
        );
        assert_eq!(e.agrees(), Ok(()));
        let Body::PermissionRequest(a) = e.body else {
            panic!("not a PermissionRequest")
        };
        let command = a.tool_input.and_then(|i| i.command).map(RawValue::get);
        assert_eq!(
            (a.tool_name, a.caller, command),
            (Some("Bash"), Caller::Main, Some(r#""touch rig-needs-input.txt""#))
        );
    }

    /// #2112: `needs-input` types a PermissionRequest alone. A payload of another event is the
    /// verb's error, which names both events, and a caller's id is read from the payload's own
    /// members.
    #[test]
    fn needs_input_types_a_permission_request_alone() {
        let e = ev(Verb::NeedsInput, r#"{"hook_event_name":"PostToolUse","tool_name":"Bash"}"#);
        assert_eq!(
            e.agrees(),
            Err("the payload's hook_event_name is PostToolUse, not PermissionRequest".into())
        );
        let e = ev(
            Verb::NeedsInput,
            r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"agent_id":"a1","command":"ls"}}"#,
        );
        let Body::PermissionRequest(a) = e.body else {
            panic!("not a PermissionRequest")
        };
        assert_eq!(a.caller, Caller::Main);
    }

    /// #2112: `notify` types a Notification alone, and a payload that names no event is one, by
    /// ruling 4 on #2119. Its type is a whole string, its message its raw JSON value, and its text
    /// the payload as read. A payload of another event is the verb's error.
    #[test]
    fn notify_types_a_notification_alone_with_its_raw_message_and_text() {
        let p = r#"{"notification_type":"permission_prompt","message":"a \"b\""}"#;
        let e = ev(Verb::Notify, p);
        assert_eq!(e.agrees(), Ok(()));
        let Body::Notification(n) = e.body else {
            panic!("not a Notification")
        };
        assert_eq!(
            (n.notification_type, n.message.map(RawValue::get), n.text),
            (Some("permission_prompt"), Some(r#""a \"b\"""#), p.as_bytes())
        );
        let e = ev(Verb::Notify, r#"{"hook_event_name":"Stop","notification_type":"idle_prompt"}"#);
        assert_eq!(e.agrees(), Err("the payload's hook_event_name is Stop, not Notification".into()));
    }

    /// #2112: `error` types PostToolUseFailure or StopFailure by the payload's own name, each with
    /// its caller from the payload's own members, and a payload that names neither is the verb's
    /// error, which names both. `is_interrupt` and `error` are top-level members alone.
    #[test]
    fn error_types_a_failed_tool_or_a_failed_turn_by_its_name() {
        let p = r#"{"hook_event_name":"PostToolUseFailure","agent_id":"a1","tool_name":"Bash","tool_input":{"is_interrupt":true},"is_interrupt":false}"#;
        let Body::PostToolUseFailure(t) = ev(Verb::Error, p).body else {
            panic!("not a PostToolUseFailure")
        };
        assert_eq!(
            (t.tool_name, t.caller, t.is_interrupt),
            (Some("Bash"), Caller::Agent("a1".into()), Some(false))
        );
        let p = r#"{"hook_event_name":"StopFailure","error":"rate_limit","last_assistant_message":"{\"agent_id\":\"a1\"}"}"#;
        let Body::StopFailure(s) = ev(Verb::Error, p).body else {
            panic!("not a StopFailure")
        };
        assert_eq!((s.caller, s.error), (Caller::Main, Some("rate_limit")));
        assert_eq!(
            read(Verb::Error, br#"{"hook_event_name":"Stop"}"#).map(|_| ()),
            Err("the payload's hook_event_name is Stop, not PostToolUseFailure or StopFailure".into())
        );
        assert_eq!(
            read(Verb::Error, b"").map(|_| ()),
            Err("the payload names no hook_event_name".into())
        );
    }

    #[test]
    fn a_mistyped_field_reads_as_none_and_the_others_read() {
        let e = ev(Verb::SubStart, r#"{"session_id":7,"agent_id":"a1"}"#);
        assert_eq!((e.head.session_id, agent(&e)), (None, Some("a1")));
        for v in ["7", "true", "null", "[]", "{}", "1.5", r#""a b""#, r#""a\u0031""#] {
            let p = format!(r#"{{"session_id":"s1","agent_id":{v}}}"#);
            let e = ev(Verb::SubIdle, &p);
            assert_eq!((e.head.session_id, agent(&e)), (Some("s1"), None), "{v}");
        }
        let p = r#"{"session_id":"s1","tool_name":7,"tool_input":"x","tool_response":{"task_id":"a1","task_type":["local_agent"],"command":"c"}}"#;
        let Body::PostToolUse(t) = ev(Verb::PostTool, p).body else {
            panic!("not a PostToolUse")
        };
        let r = t.tool_response.expect("a tool_response");
        assert_eq!(
            (t.tool_name, t.tool_input.is_none(), r.task_id, r.task_type),
            (None, true, Some("a1"), None)
        );
        assert_eq!(r.command.map(RawValue::get), Some(r#""c""#));
    }

    #[test]
    fn the_first_of_two_same_named_members_wins() {
        let e = ev(
            Verb::SubStart,
            r#"{"session_id":"s1","session_id":"s2","agent_id":"a1","agent_id":"a2"}"#,
        );
        assert_eq!((e.head.session_id, agent(&e)), (Some("s1"), Some("a1")));
        let e = ev(Verb::SubStop, r#"{"session_id":"s1","agent_id":"../x","agent_id":"a1"}"#);
        assert_eq!(agent(&e), None, "the first wins, not the first plain one");
        let p = r#"{"session_id":"s1","tool_name":"TaskStop","tool_input":{"task_id":"t1","task_id":"t2"},"tool_response":{"task_type":"local_agent","task_type":"in_process_teammate","task_id":"a1"}}"#;
        let Body::PostToolUse(t) = ev(Verb::PostTool, p).body else {
            panic!("not a PostToolUse")
        };
        let (i, r) = (t.tool_input.expect("a tool_input"), t.tool_response.expect("a tool_response"));
        assert_eq!(
            (t.tool_name, i.task_id, r.task_type, r.task_id),
            (Some("TaskStop"), Some("t1"), Some("local_agent"), Some("a1"))
        );
    }

    #[test]
    fn a_key_with_an_escape_names_no_field() {
        let e = ev(Verb::SubStart, r#"{"session_id":"s1","agent\u005fid":"a1"}"#);
        assert_eq!((e.head.session_id, agent(&e)), (Some("s1"), None));
        let e = ev(Verb::SubStart, r#"{"session\u005fid":"s1","agent_id":"a1"}"#);
        assert_eq!((e.head.session_id, agent(&e)), (None, Some("a1")));
    }

    #[test]
    fn a_cut_payload_types_the_members_before_the_cut() {
        let e = ev(Verb::SubStart, r#"{"session_id":"s1","agent_id":"near1","m":"xxxx"#);
        assert_eq!((e.head.session_id, agent(&e)), (Some("s1"), Some("near1")));
        let e = ev(Verb::SubStart, r#"{"session_id":"s1","agent_id":"ne"#);
        assert_eq!((e.head.session_id, agent(&e)), (Some("s1"), None));
    }

    /// The payload's `hook_event_name` reads as a plain id or none, as every id does. So a name
    /// that is no plain id names no event and agrees with any verb. A plain one reads as written.
    #[test]
    fn a_name_that_is_no_plain_id_names_no_event() {
        for v in ["7", "null", r#""""#, r#""a b""#, r#""../x""#, r#""Sub\u0061gentStart""#] {
            let p = format!(r#"{{"session_id":"s1","hook_event_name":{v}}}"#);
            let e = ev(Verb::SubStart, &p);
            assert_eq!((e.head.hook_event_name, e.agrees()), (None, Ok(())), "{v}");
        }
        let e = ev(Verb::SubStart, r#"{"session_id":"s1","hook_event_name":"Notification"}"#);
        assert_eq!(e.head.hook_event_name, Some("Notification"));
    }

    /// #2112: `session`'s payload is typed by its own name. A name that is none of its three
    /// events, or no name, is the error, and no struct is guessed.
    #[test]
    fn a_session_payload_types_by_its_own_name_and_needs_one() {
        let p = |e: &str| format!(r#"{{"hook_event_name":{e},"session_id":"s1","cwd":"/a","new_cwd":"/b","source":"resume"}}"#);
        assert!(matches!(
            read(Verb::Session, p(r#""SessionStart""#).as_bytes()).map(|e| e.body),
            Ok(Body::SessionStart(SessionStart {
                cwd: Some("/a"),
                source: Some("resume"),
                ..
            }))
        ));
        assert!(matches!(
            read(Verb::Session, p(r#""UserPromptSubmit""#).as_bytes()).map(|e| e.body),
            Ok(Body::UserPromptSubmit(UserPromptSubmit { cwd: Some("/a"), .. }))
        ));
        assert!(matches!(
            read(Verb::Session, p(r#""CwdChanged""#).as_bytes()).map(|e| e.body),
            Ok(Body::CwdChanged(CwdChanged {
                cwd: Some("/a"),
                new_cwd: Some("/b"),
                ..
            }))
        ));
        let not_a_string = Err("the payload's hook_event_name is not a string".to_string());
        for v in ["null", "7"] {
            assert_eq!(read(Verb::Session, p(v).as_bytes()).map(|_| ()), not_a_string, "{v}");
        }
        assert_eq!(
            read(Verb::Session, p(r#""a b""#).as_bytes()).map(|_| ()),
            Err("the payload's hook_event_name names no event".to_string())
        );
        let none = Err("the payload names no hook_event_name".to_string());
        assert_eq!(read(Verb::Session, br#"{"session_id":"s1"}"#).map(|_| ()), none);
        assert_eq!(read(Verb::Session, b"").map(|_| ()), none, "no payload");
        assert_eq!(
            read(Verb::Session, p(r#""Stop""#).as_bytes()).map(|_| ()),
            Err("the payload's hook_event_name is Stop, not SessionStart, UserPromptSubmit or CwdChanged".into())
        );
    }

    /// #1403, #1487: `pre-tool`'s caller is the payload's own `agent_id`: the main thread with none,
    /// an agent for a plain id, refused for any other value, null too. An `agent_id` inside
    /// `tool_input` is no caller. A payload of another event is the verb's error, by
    /// [`HookEvent::agrees`] (#2112).
    #[test]
    fn a_pre_tool_caller_is_its_own_agent_id_and_its_event_is_pre_tool_use() {
        let long = format!("a{}-0123456789abcdef", "x".repeat(64));
        let pre = |members: &str| {
            let p = format!(r#"{{"hook_event_name":"PreToolUse","session_id":"s1"{members}}}"#);
            match read(Verb::PreTool, p.as_bytes()).map(|e| e.body) {
                Ok(Body::PreToolUse(e)) => e.caller,
                other => panic!("not a PreToolUse: {other:?}"),
            }
        };
        assert_eq!(pre(""), Caller::Main);
        assert_eq!(pre(r#","tool_input":{"agent_id":"a1"}"#), Caller::Main);
        assert_eq!(pre(r#","agent_id":"a1""#), Caller::Agent("a1".into()));
        for v in [format!(r#""{long}""#), "null".into(), "7".into(), r#""../x""#.into()] {
            assert_eq!(pre(&format!(r#","agent_id":{v}"#)), Caller::Refused, "{v}");
        }
        let post = ev(Verb::PreTool, r#"{"hook_event_name":"PostToolUse","session_id":"s1"}"#);
        assert_eq!(
            post.agrees(),
            Err("the payload's hook_event_name is PostToolUse, not PreToolUse".into())
        );
    }

    /// #1403, #2112: `post-tool`'s caller is the payload's own `agent_id`, as `pre-tool`'s is, and a
    /// payload of another event is the verb's error, by [`HookEvent::agrees`].
    #[test]
    fn a_post_tool_caller_is_its_own_agent_id_and_its_event_is_post_tool_use() {
        let p = r#"{"hook_event_name":"PostToolUse","session_id":"s1","agent_id":"a2","tool_name":"Bash"}"#;
        let Ok(Body::PostToolUse(e)) = read(Verb::PostTool, p.as_bytes()).map(|e| e.body) else {
            panic!("not a PostToolUse")
        };
        assert_eq!(e.caller, Caller::Agent("a2".into()));
        let pre = ev(Verb::PostTool, r#"{"hook_event_name":"PreToolUse","session_id":"s1"}"#);
        assert_eq!(
            pre.agrees(),
            Err("the payload's hook_event_name is PreToolUse, not PostToolUse".into())
        );
    }

    /// #1658: a file tool's PostToolUse names its file, `file_path` or `notebook_path`, and a payload
    /// the input cut inside `tool_input`, past the file's member, still names it.
    #[test]
    fn a_file_tools_path_reads_and_survives_a_cut_inside_its_input() {
        fn file(p: &str) -> (Option<&str>, Option<&str>) {
            match read(Verb::PostTool, p.as_bytes()).map(|e| e.body) {
                Ok(Body::PostToolUse(PostToolUse { tool_input: Some(i), .. })) => (i.file_path, i.notebook_path),
                other => panic!("no tool_input for {p}: {other:?}"),
            }
        }
        let head = r#"{"hook_event_name":"PostToolUse","session_id":"s1","tool_name":"Write","tool_input":{"#;
        assert_eq!(
            file(&format!(r#"{head}"file_path":"/a/f","content":"x"}}}}"#)),
            (Some("/a/f"), None)
        );
        assert_eq!(
            file(&format!(r#"{head}"notebook_path":"/a/n.ipynb"}}}}"#)),
            (None, Some("/a/n.ipynb"))
        );
        assert_eq!(file(&format!(r#"{head}"file_path":"/a/f","content":"xxxx"#)), (Some("/a/f"), None));
        assert_eq!(file(&format!(r#"{head}"file_path":"/a\"b","content":"x"}}}}"#)), (None, None));
    }

    /// A folder or a path with an escape in it reads as none, as session's byte scan refused one
    /// before (#2112): the walk keeps the escape, and a borrowed str cannot.
    #[test]
    fn a_session_folder_with_an_escape_reads_as_none() {
        let e = read(
            Verb::Session,
            br#"{"hook_event_name":"CwdChanged","cwd":"/a\\b","new_cwd":"\/b","transcript_path":"/t"}"#,
        )
        .unwrap();
        let Body::CwdChanged(c) = e.body else { panic!("not a CwdChanged") };
        assert_eq!((c.cwd, c.new_cwd, c.transcript_path), (None, None, Some("/t")));
    }
}
