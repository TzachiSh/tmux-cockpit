//! The payload a `sub-*` verb, `pre-tool`, `post-tool`, `needs-input`, `notify`, `session` or
//! `error` reads,
//! typed (#2119, #2112): the head every event carries, the session, the event's name and the prompt
//! so far, and one struct per event with the fields its verb reads. A sub verb, `pre-tool`,
//! `post-tool`, `needs-input` or `notify` picks the struct, and a payload that names another event is a fault
//! ([`HookEvent::agrees`], ruling 4 on #2119). `session` takes four events and `error` two, and
//! the payload's own name picks the struct ([`named`]): one that names none of them is a fault.
//!
//! serde derive fills each struct from the member walk ([`Members`]), never from the text, so a
//! payload the input cut (256 KB) keeps the members before the cut. [`Fields`] hands derive only
//! the fields a struct names, each the first member of that name ([`Members::get`]). A missing
//! field, one of another type and an id that is not plain each read as none, and the other
//! fields still read. A key with an escape in it names no field, as the walk reads keys as
//! written.
use super::Verb;
use super::subs::{Members, plain_id, plain_id_str};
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
    PostToolBatch(PostToolBatch),
    PermissionRequest(PermissionRequest<'a>),
    PostToolUseFailure(PostToolUseFailure<'a>),
    StopFailure(StopFailure<'a>),
    Stop(Stop<'a>),
    SessionEnd(SessionEnd<'a>),
    SessionStart(SessionStart<'a>),
    UserPromptSubmit(UserPromptSubmit<'a>),
    UserPromptExpansion(UserPromptExpansion<'a>),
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
    PostToolBatch,
    PermissionRequest,
    PostToolUseFailure,
    StopFailure,
    Stop,
    SessionEnd,
    SessionStart,
    UserPromptSubmit,
    UserPromptExpansion,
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
            Event::PostToolBatch => "PostToolBatch",
            Event::PermissionRequest => "PermissionRequest",
            Event::PostToolUseFailure => "PostToolUseFailure",
            Event::StopFailure => "StopFailure",
            Event::Stop => "Stop",
            Event::SessionEnd => "SessionEnd",
            Event::SessionStart => "SessionStart",
            Event::UserPromptSubmit => "UserPromptSubmit",
            Event::UserPromptExpansion => "UserPromptExpansion",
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
            Body::PostToolBatch(_) => Event::PostToolBatch,
            Body::PermissionRequest(_) => Event::PermissionRequest,
            Body::PostToolUseFailure(_) => Event::PostToolUseFailure,
            Body::StopFailure(_) => Event::StopFailure,
            Body::Stop(_) => Event::Stop,
            Body::SessionEnd(_) => Event::SessionEnd,
            Body::SessionStart(_) => Event::SessionStart,
            Body::UserPromptSubmit(_) => Event::UserPromptSubmit,
            Body::UserPromptExpansion(_) => Event::UserPromptExpansion,
            Body::CwdChanged(_) => Event::CwdChanged,
            Body::Notification(_) => Event::Notification,
        }
    }
}

impl HookEvent<'_> {
    /// The tool a grant's matcher reads: PostToolUse's and PermissionRequest's `tool_name`, none for
    /// any other event.
    pub fn tool(&self) -> Option<&str> {
        match &self.body {
            Body::PostToolUse(e) => e.tool_name,
            Body::PermissionRequest(e) => e.tool_name,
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
    /// A name that is no plain id reads as none.
    #[serde(borrow, deserialize_with = "id")]
    pub agent_type: Option<&'a str>,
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

/// PreToolUse, as `pre-tool` reads it: who calls the tool.
/// The caller is read from the walk ([`caller`]), not by serde.
#[derive(Debug)]
pub struct PreToolUse {
    pub caller: Caller,
}

/// PostToolBatch, as `tool-batch` reads it: whose calls are all over (#3477). The caller is read as [`PreToolUse`]'s is.
#[derive(Debug)]
pub struct PostToolBatch {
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
    #[serde(skip)]
    pub input: Option<&'a RawValue>,
    #[serde(borrow, deserialize_with = "object")]
    pub tool_response: Option<TaskStopResponse<'a>>,
}

/// A PostToolUse's `tool_input`: a TaskStop's task id, a Skill's name (#3238), a Bash call's command ([`AskInput`]), who a SendMessage is for, and the file a file tool wrote, `file_path`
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
    #[serde(borrow, deserialize_with = "lenient")]
    pub skill: Option<&'a str>,
    /// Who a SendMessage writes to (#3482).
    #[serde(borrow, deserialize_with = "lenient")]
    pub to: Option<&'a str>,
    #[serde(borrow)]
    pub command: Option<&'a RawValue>,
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
    /// How an Agent call ended or what it started, and that agent's id.
    #[serde(borrow, deserialize_with = "lenient")]
    pub status: Option<&'a str>,
    #[serde(borrow, rename = "agentId", deserialize_with = "id")]
    pub agent_id: Option<&'a str>,
    /// The name of the agent it started, which a teammate's messages give (#3482).
    #[serde(borrow, deserialize_with = "id")]
    pub name: Option<&'a str>,
    /// The shell that a Bash call left running.
    #[serde(borrow, rename = "backgroundTaskId", deserialize_with = "id")]
    pub background_task_id: Option<&'a str>,
}

/// PermissionRequest, as `needs-input` reads it: the tool the person is asked to allow, who calls
/// it, which the ask's entry names (#1403), its input, and the transcript, which the ask plugin finds
/// its ask in (#1507). `input` is the whole `tool_input` as sent, none when the payload was cut in
/// it. That and the caller are read from the walk ([`caller`]), not by serde.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PermissionRequest<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub tool_name: Option<&'a str>,
    #[serde(skip)]
    pub caller: Caller,
    #[serde(borrow, deserialize_with = "object")]
    pub tool_input: Option<AskInput<'a>>,
    #[serde(skip)]
    pub input: Option<&'a RawValue>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub transcript_path: Option<&'a str>,
}

/// A PermissionRequest's and a failed call's `tool_input`: a Bash call's command, as its raw JSON value, which the
/// ask's program rule reads with its escapes as written (#1330, #1334).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AskInput<'a> {
    #[serde(borrow)]
    pub command: Option<&'a RawValue>,
}

/// PostToolUseFailure, as `error` reads it: the failed tool, its input and its caller, as [`PostToolUse`]'s,
/// and whether the person stopped it with Esc, `is_interrupt`, a top-level member only (#1330).
/// The caller is read from the walk ([`caller`]), not by serde.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PostToolUseFailure<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub tool_name: Option<&'a str>,
    #[serde(skip)]
    pub caller: Caller,
    #[serde(borrow, deserialize_with = "object")]
    pub tool_input: Option<AskInput<'a>>,
    #[serde(skip)]
    pub input: Option<&'a RawValue>,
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
    #[serde(skip)]
    pub title: Title,
}

/// UserPromptSubmit, as `session` reads it: the folder, the transcript and the title, read as
/// [`SessionStart`] reads them.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UserPromptSubmit<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub cwd: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub transcript_path: Option<&'a str>,
    #[serde(borrow)]
    pub prompt: Option<&'a RawValue>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub permission_mode: Option<&'a str>,
    #[serde(skip)]
    pub title: Title,
}

impl<'a> UserPromptSubmit<'a> {
    /// Who began the turn, by the frame Claude Code puts a prompt in that it did not get from the prompt box.
    pub fn began(&self) -> Began<'a> {
        self.prompt.map_or(Began::NoFrame, |p| began(p.get()))
    }

    /// Whether Claude Code runs a shell command of this prompt's turn without stopping to ask the user (#3404), by
    /// <https://code.claude.com/docs/en/permission-modes>. default and acceptEdits ask, dontAsk refuses, and what plan
    /// does hangs on settings the payload does not show. A mode not known here, or none, counts as one that asks.
    pub fn runs_unasked(&self) -> bool {
        matches!(self.permission_mode, Some("auto" | "bypassPermissions"))
    }
}

/// Who began a turn, the one rule for it (#3477, #3482). The payload names no origin, so the frame at the prompt's start tells,
/// each as the transcripts of December 2026 hold it. A person who types a frame's words at the start of a prompt reads as that frame.
#[derive(Debug, PartialEq, Eq)]
pub enum Began<'a> {
    /// No frame. Mostly a person who typed, but it never proves one: what a schedule or a `/loop` step
    /// looks like is not known.
    NoFrame,
    /// A frame of Claude Code's that doesn't read as one of those below.
    Unread,
    /// Another session's message, by cockpit or by Claude Code's own SendMessage.
    Session,
    /// A mod's own prompt, by the mod's name. cockpit's tells that messages wait.
    Plugin(&'a str),
    /// The reports of the session's own subagents, by id or name, or of its teammates, by name. More than one can come at once.
    Helpers(Vec<&'a str>),
    /// A task in the background ended or spoke, by its id: a command, a monitor, or a subagent.
    Task(&'a str),
}

/// [`UserPromptSubmit::began`] on the raw JSON string of a prompt. A mod's name that is not plain gives [`Began::Unread`].
fn began(prompt: &str) -> Began<'_> {
    let helpers = |open: &str| {
        let ids = prompt
            .split(open)
            .skip(1)
            .map(|s| s.split_once("\\\"").and_then(|(id, _)| plain_id_str(id)));
        let ids = ids.collect::<Option<Vec<_>>>().filter(|v| !v.is_empty());
        ids.map_or(Began::Unread, Began::Helpers)
    };
    let text = prompt.strip_prefix('"').unwrap_or_default();
    if let Some(rest) = text.strip_prefix("Another Claude session sent a message:\\n") {
        if rest.starts_with("<cross-session-message ") {
            Began::Session
        } else if rest.starts_with("<agent-message ") {
            helpers("\\n<agent-message from=\\\"")
        } else {
            helpers("\\n<teammate-message teammate_id=\\\"")
        }
    } else if let Some(rest) = text.strip_prefix("<task-notification>") {
        let id = rest.strip_prefix("\\n<task-id>").and_then(|r| r.split_once('<'));
        id.and_then(|(id, _)| plain_id_str(id)).map_or(Began::Unread, Began::Task)
    } else {
        let name = text.strip_prefix("The ").and_then(|r| r.split_once(" plugin sent a message:\\n"));
        match name {
            Some((n, _)) if !n.contains("\\n") => plain_id_str(n).map_or(Began::Unread, Began::Plugin),
            _ => Began::NoFrame,
        }
    }
}

/// UserPromptExpansion, as `session` reads it: a command the user typed that became a prompt, a skill
/// or custom command, or a prompt of an MCP server (#3238).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UserPromptExpansion<'a> {
    #[serde(borrow, deserialize_with = "lenient")]
    pub expansion_type: Option<&'a str>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub command_name: Option<&'a str>,
}

/// `session_title`, the name a session was given inside Claude Code, by `/rename`, `--name` or a
/// hook (#3151). It is read from the walk ([`title`]), not by serde.
#[derive(Debug, Default, PartialEq, Eq)]
pub enum Title {
    /// The payload does not tell: it was cut or broke before its end, or the value is no string.
    /// It never counts as [`Title::No`], which would let a name the user typed be replaced.
    #[default]
    Unread,
    No,
    Is(String),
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
        Verb::ToolBatch => Body::PostToolBatch(PostToolBatch { caller: caller(&m) }),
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
const SESSION: [Event; 4] = [
    Event::SessionStart,
    Event::UserPromptSubmit,
    Event::UserPromptExpansion,
    Event::CwdChanged,
];

/// The events `error` types, PostToolUseFailure and StopFailure, which both run `agent-state error`
/// (#1331, #2112), in the order its error names them.
const FAILURE: [Event; 2] = [Event::PostToolUseFailure, Event::StopFailure];

/// The payload's [`Title`], its escapes read, as a title may hold any letter.
fn title(m: &Members<'_>) -> Title {
    match m.get("session_title") {
        Some(v) => serde_json::from_str(v.get()).map_or(Title::Unread, Title::Is),
        None if m.whole() => Title::No,
        None => Title::Unread,
    }
}

/// The struct of a verb that takes several events, `session` ([`SESSION`]) or `error`
/// ([`FAILURE`]): the one of `events` its `hook_event_name` names, from the walk `m` and its head.
/// A payload that names no event, or one that is no plain id ([`Head`]), or another event, is the
/// error: no event is guessed (#2112).
fn named<'a>(m: &Members<'a>, head: &Head<'a>, events: &[Event]) -> Result<Body<'a>, String> {
    Ok(match events.iter().copied().find(|e| head.hook_event_name == Some(e.name())) {
        Some(Event::SessionStart) => Body::SessionStart(SessionStart {
            title: title(m),
            ..typed(m).map_err(fault)?
        }),
        Some(Event::UserPromptSubmit) => Body::UserPromptSubmit(UserPromptSubmit {
            title: title(m),
            ..typed(m).map_err(fault)?
        }),
        Some(Event::UserPromptExpansion) => Body::UserPromptExpansion(typed(m).map_err(fault)?),
        Some(Event::CwdChanged) => Body::CwdChanged(typed(m).map_err(fault)?),
        Some(Event::PostToolUseFailure) => Body::PostToolUseFailure(PostToolUseFailure {
            input: m.get("tool_input"),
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
    e.input = m.get("tool_input");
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
    e.input = m.get("tool_input");
    Ok(Body::PermissionRequest(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claim 7 and the main flow of an answer not seen: a prompt is taken for a person's only where no frame names another
    /// sender, and each frame names it. The task's payload is recorded. The others are written by the frames that
    /// transcripts of December 2026 hold, with made-up words.
    #[test]
    fn each_frame_of_a_prompt_names_who_began_the_turn() {
        let began = |text: &str| {
            let p = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": text}).to_string();
            let Body::UserPromptSubmit(e) = read(Verb::Session, p.as_bytes()).unwrap().body else {
                panic!("{p}")
            };
            format!("{:?}", e.began())
        };
        let from = |frames: &str| format!("Another Claude session sent a message:\n{frames}\n\nThis came from another session.");
        let mate = |n: &str| format!("<teammate-message teammate_id=\"{n}\" color=\"blue\">\nDone.\n</teammate-message>");
        for (text, who) in [
            (
                from("<cross-session-message from=\"uds:/x.sock\" from-name=\"Lead\">\nGo on.\n</cross-session-message>"),
                "Session",
            ),
            (from("<agent-message from=\"a1\">\nDone.\n</agent-message>"), r#"Helpers(["a1"])"#),
            (from(&mate("Ann")), r#"Helpers(["Ann"])"#),
            (from(&[mate("Ann"), mate("Bob")].join("\n\n")), r#"Helpers(["Ann", "Bob"])"#),
            (
                "The cockpit-events plugin sent a message:\n1 message waits from an agent".into(),
                r#"Plugin("cockpit-events")"#,
            ),
            ("The my.mod plugin sent a message:\nGo on.".into(), "Unread"),
            ("fix the tests".into(), "NoFrame"),
            ("The plugin sent a message:\nwhy?".into(), "NoFrame"),
            ("what does <task-notification>\n<task-id>b1</task-id> mean?".into(), "NoFrame"),
            (from("<new-frame from=\"a1\">"), "Unread"),
            ("<task-notification>\n<new-frame>".into(), "Unread"),
        ] {
            assert_eq!(began(&text), who, "{text}");
        }
        let task = include_bytes!("../../../tests/fixtures/hook-payloads/wake-shell-finished.json");
        let Body::UserPromptSubmit(e) = read(Verb::Session, task).unwrap().body else {
            panic!()
        };
        assert_eq!(e.began(), Began::Task("bbdehs0jn"));
    }
}
