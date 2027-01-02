//! agent-state session and sub-reconcile: the pane's session id, its folder and its transcript as
//! pane options (#302, #312, #323, #1691, #1624). `session` takes all three from the payload of
//! SessionStart, UserPromptSubmit and CwdChanged, typed by the event it names
//! ([`super::event::read`], #2112). `sub-reconcile` takes the id alone from Stop's. Both go through
//! the session plugin under the dispatcher ([`super::plugins`]), which reads and plans with
//! [`READ`], [`had`], [`seen`] and [`calls`]. Every value is
//! untrusted: each is checked, then set with `set-option -p`, which expands no format, in a call
//! of its own. The pane comes in TMUX_PANE, which each thin entry sets, and the verbs write on it
//! only in a tmux pane, with TMUX set too ([`super::env::Env::tmux_pane`], #2069). A nested
//! claude's hook never gets here: the hook's gate stops it first (#1750, #1992).
use super::event::{Body, HookEvent, Title};
use crate::data::numbers::{NUMBERS, Numbers};
use crate::data::{RESTARTED, SANDBOXED};
use crate::name::{KEPT, Named, OWNED, agents_off, if_agents};
use std::path::Path;

/// What the hook takes from a payload, each value checked.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// `session_id`, a session id by [`crate::board::is_session_id`].
    pub sid: Option<String>,
    /// CwdChanged's `new_cwd`, else `cwd`: a whole JSON string naming an existing folder by an
    /// absolute path with no control byte ([`crate::data::workdir::settable`]).
    pub dir: Option<String>,
    /// `transcript_path` resolved, when [`crate::data::transcript::under`] takes it below the
    /// projects dir of `config`.
    pub tp: Option<String>,
    /// The payload is a SessionStart that launched claude: `hook_event_name` `SessionStart` and
    /// `source` `startup` or `resume`, each a whole JSON string as `dir` is read (#2077). Its
    /// `cwd` is the folder claude was started in, where `claude --resume` found the session.
    /// `compact` runs in a claude that started before it, whose folder may have moved since.
    pub launch: bool,
    /// #2290: on a SessionStart, and at any event that gives the pane a new id or finds no claude
    /// named on it (#2969), the claude process the hook runs under ([`claude_of`]), which [`calls`]
    /// writes as `@cockpit_claude_pid`, or `Some(None)` for none, which unsets it. `None` for any
    /// other event, which leaves the option as it is.
    pub claude: Option<Option<String>>,
    /// #3043: whether that claude runs in a sandbox ([`crate::data::agents::trace`]), which
    /// [`calls`] writes as [`SANDBOXED`], and unsets when it is empty. `None` leaves the option.
    pub trace: Option<&'static str>,
    /// #3009: the command tmux names the pane by, which [`calls`] writes as `@cockpit_agent_cmd`,
    /// when this claude is the one in front (crate::hook::plugins::session).
    pub cmd: Option<String>,
    /// #3406: what [`SOCKET`](crate::msg::SOCKET) has to hold, the claude and where it takes messages, on a SessionStart
    /// and a prompt
    pub socket: Option<String>,
    /// #3064: a SessionStart of `resume`, whose claude takes over a name a restart or a restore kept
    pub resumed: bool,
}

/// #2290: the claude process a hook runs under, in the pane `had` was read of, named by
/// [`crate::data::agents::hook_mark`] under the proc root `root`: `pid` is the hook's
/// `CLAUDE_PID`, which Claude Code sets "to its own process ID in the subprocesses it spawns:
/// Bash and PowerShell tool commands and hook commands" (<https://code.claude.com/docs/en/env-vars>).
/// `None` when there is none: no `CLAUDE_PID`, as from a Claude Code before 2.1.214, a value that
/// is no pid, or a pid whose `/proc` stat cannot be read. The hook says nothing then, and the
/// option is unset ([`calls`]).
pub fn claude_of(pid: Option<&str>, root: &Path, had: &Had) -> Option<String> {
    crate::data::agents::hook_mark(root, pid?, &had.pane_pid, &had.server)
}

/// The ids and the folder in `ev`, a typed payload, under the config dir `config`
/// ([`crate::data::config_dir_for`]): the one reader of a payload's session id. A Stop gives the
/// id alone (#1624), with no folder and no transcript, as review-gate's Stop saved it. Any other
/// event's body sees nothing.
pub fn seen(ev: &HookEvent<'_>, config: Option<&Path>) -> Seen {
    let sid = ev.head.session_id.filter(|s| crate::board::is_session_id(s)).map(str::to_string);
    let resumed = matches!(&ev.body, Body::SessionStart(e) if e.source == Some("resume"));
    let (cwd, new_cwd, tp, launch) = match &ev.body {
        Body::SessionStart(e) => (e.cwd, None, e.transcript_path, matches!(e.source, Some("startup" | "resume"))),
        Body::UserPromptSubmit(e) => (e.cwd, None, e.transcript_path, false),
        Body::CwdChanged(e) => (e.cwd, e.new_cwd, e.transcript_path, false),
        Body::Stop(_) => return Seen { sid, ..Seen::default() },
        _ => return Seen::default(),
    };
    let dir = new_cwd
        .filter(|v| !v.is_empty())
        .or(cwd)
        .filter(|d| crate::data::workdir::settable(d))
        .map(str::to_string);
    let tp = tp.and_then(|t| {
        let root = crate::data::transcript::projects_of(config?);
        crate::data::transcript::under(&root, t)?.to_str().map(str::to_string)
    });
    Seen {
        sid,
        dir,
        tp,
        launch,
        claude: None,
        trace: None,
        cmd: None,
        socket: None,
        resumed,
    }
}

/// The one read of the pane's options: the pane's own id, the claude process a SessionStart
/// named (#2290) and the account mod's mark (#2646), each \x1f in them a space so the fields
/// stay apart, and 1 when the pane has a bill (#3238). \x1f alone, not `data::clean_option!`'s whole class: this is one display-message
/// record, which `data::options_and_reads` cuts only at a newline followed by the next read's key,
/// so a newline or a tab in a value stays in its field. Then the id saved before, the folder
/// the hooks saw last, the folder, whether [`RESTARTED`] names the pane's process, its
/// `#{pane_pid}` (#2671), and whether the folder as
/// found at the session's start is recorded. tmux answers display-message for a target it cannot find as for no pane, every field
/// empty (#2336), so the pane's id names the pane that answered. A read that tmux cut never gets
/// here: the dispatcher's one read fails on it ([`crate::data::options_and_reads`], #2414).
/// First after the id, the pane's process, the server's, the pane's command and the stored one
/// (#3009). tmux leaves no control character in a command, so the stored one has none either.
pub const READ: &str = "#{pane_id}\u{1f}#{pane_pid}\u{1f}#{pid}\u{1f}#{pane_current_command}\u{1f}#{@cockpit_agent_cmd}\u{1f}#{s/\u{1f}/ /:#{@cockpit_claude_pid}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_bill_mod}}\u{1f}#{?#{@cockpit_bill}#{@cockpit_bill_file},1,}\u{1f}#{@cockpit_session}\u{1f}#{@cockpit_cwd}\u{1f}#{@cockpit_dir}\u{1f}#{?#{@cockpit_restarted},#{?#{==:#{@cockpit_restarted},#{pane_pid}},1,2},0}\u{1f}#{?#{@cockpit_dir_before},1,0}\u{1f}#{s/\u{1f}/ /:#{@cockpit_sandboxed}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_role}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_role_by}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_desc}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_desc_by}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_desc_branch}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_desc_at}}\u{1f}#{?#{@cockpit_role_auto},1,}\u{1f}#{?#{@cockpit_desc_auto},1,}\u{1f}#{s/\u{1f}/ /:#{@cockpit_title}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_titled}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_socket}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_numbers}}";

/// What [`READ`] found.
#[derive(Debug, PartialEq, Eq)]
pub struct Had {
    /// #3009: the pane's process and the tmux server's.
    pub pane_pid: String,
    pub server: String,
    /// #3009: the command tmux names the pane by, and `@cockpit_agent_cmd`.
    pub cmd: String,
    pub stored: String,
    /// #2290: `@cockpit_claude_pid`, the claude process the hooks last named.
    pub pid: String,
    /// #2646: `@cockpit_bill_mod`, the account mod's mark.
    pub mark: String,
    /// The pane has a bill: the option, or its file.
    pub billed: bool,
    pub cur: String,
    pub seen: String,
    pub was: String,
    /// #2671: [`RESTARTED`]: `None` unset, `Some(true)` when it names the pane's process, which
    /// `cockpit-tui resume restart` started with no SessionStart since, and `Some(false)` when
    /// it names another, an older process or a resume that never started.
    pub restarted: Option<bool>,
    /// @cockpit_dir_before is set.
    pub rec: bool,
    /// #3043: [`SANDBOXED`] as it is, empty when unset.
    pub trace: String,
    /// #3064: the pane's name and its mark ([`BY`](crate::name::BY)), each empty when unset.
    pub role: String,
    pub role_by: String,
    /// #3064: the description, its mark ([`DESC_BY`](crate::name::DESC_BY)) and the mark of its branch.
    pub desc: String,
    pub desc_by: String,
    pub desc_branch: String,
    /// When the claude wrote it or was last reminded of it ([`DESC_AT`](crate::name::DESC_AT)).
    pub desc_at: String,
    /// #3112: whether cockpit gave the name and the description, and the session's title.
    pub role_auto: bool,
    pub desc_auto: bool,
    pub title: String,
    /// #3151: the session and its title as cockpit left it ([`TITLED`](crate::name::TITLED)).
    pub titled: String,
    /// #3406: [`SOCKET`](crate::msg::SOCKET) as it is.
    pub socket: String,
    /// #3439: [`NUMBERS`] as it is.
    pub numbers: String,
}

/// [`READ`]'s answer for `pane`, when `pane` answered for itself ([`crate::data::pane_answer`]): a
/// pane that is gone answers with no id (#2336). The rest is parsed from the right first, since a
/// hand-set folder may hold any byte. The last two are the address of its claude and the numbers it named. Before them, the ten are the pane's name and its mark, its
/// description, that one's mark, its branch and its time, whether cockpit gave each of the two, the session's title and
/// the one cockpit gave it. Before them comes
/// [`SANDBOXED`], the one before it 1 when the record is, and the one before that 1 when [`RESTARTED`] names the pane's process,
/// 2 when it names another, and 0 when it is unset.
pub fn had(out: &str, pane: &str) -> Option<Had> {
    let rest = crate::data::pane_answer(pane, out)?;
    let (rest, numbers) = rest.rsplit_once('\u{1f}')?;
    let (rest, socket) = rest.rsplit_once('\u{1f}')?;
    let (rest, titled) = rest.rsplit_once('\u{1f}')?;
    let (rest, title) = rest.rsplit_once('\u{1f}')?;
    let (rest, desc_auto) = rest.rsplit_once('\u{1f}')?;
    let (rest, role_auto) = rest.rsplit_once('\u{1f}')?;
    let (rest, desc_at) = rest.rsplit_once('\u{1f}')?;
    let (rest, desc_branch) = rest.rsplit_once('\u{1f}')?;
    let (rest, desc_by) = rest.rsplit_once('\u{1f}')?;
    let (rest, desc) = rest.rsplit_once('\u{1f}')?;
    let (rest, role_by) = rest.rsplit_once('\u{1f}')?;
    let (rest, role) = rest.rsplit_once('\u{1f}')?;
    let (rest, trace) = rest.rsplit_once('\u{1f}')?;
    let (rest, rec) = rest.rsplit_once('\u{1f}')?;
    let rec = rec == "1";
    let (rest, restarted) = rest.rsplit_once('\u{1f}')?;
    let restarted = match restarted {
        "1" => Some(true),
        "2" => Some(false),
        _ => None,
    };
    let (pane_pid, rest) = rest.split_once('\u{1f}')?;
    let (server, rest) = rest.split_once('\u{1f}')?;
    let (cmd, rest) = rest.split_once('\u{1f}')?;
    let (stored, rest) = rest.split_once('\u{1f}')?;
    let (pid, rest) = rest.split_once('\u{1f}')?;
    let (mark, rest) = rest.split_once('\u{1f}')?;
    let (billed, rest) = rest.split_once('\u{1f}')?;
    let (cur, rest) = rest.split_once('\u{1f}')?;
    let (seen, was) = rest.split_once('\u{1f}')?;
    Some(Had {
        pane_pid: pane_pid.into(),
        server: server.into(),
        cmd: cmd.into(),
        stored: stored.into(),
        pid: pid.into(),
        mark: mark.into(),
        billed: billed == "1",
        cur: cur.into(),
        seen: seen.into(),
        was: was.into(),
        restarted,
        rec,
        trace: trace.into(),
        role: role.into(),
        role_by: role_by.into(),
        desc: desc.into(),
        desc_by: desc_by.into(),
        desc_branch: desc_branch.into(),
        desc_at: desc_at.into(),
        role_auto: role_auto == "1",
        desc_auto: desc_auto == "1",
        title: title.into(),
        titled: titled.into(),
        socket: socket.into(),
        numbers: numbers.into(),
    })
}

/// #3064: whether what an agent set stays on the pane once [`calls`] are made for `seen`, `by` its
/// mark. It goes when another claude than the one that set it is the pane's, but for a [`KEPT`] one,
/// which the claude that resumes takes over.
fn stays(seen: &Seen, by: &str) -> bool {
    match &seen.claude {
        Some(c) if c.as_deref() != Some(by) => seen.resumed && by == KEPT && c.is_some(),
        _ => true,
    }
}

/// #3064: whose name the pane holds once [`calls`] are made for `seen` ([`stays`]).
pub fn named(seen: &Seen, had: &Had) -> Named {
    if had.role.is_empty() {
        Named::No
    } else if had.role_by.is_empty() {
        Named::User(had.role.clone())
    } else if !stays(seen, &had.role_by) {
        Named::No
    } else if had.role_auto {
        Named::Cockpits
    } else {
        Named::Agent(had.role.clone())
    }
}

/// #3151: what the hook does about the session's title inside Claude Code, so that it and the pane's name are
/// one. A `/clear` and a fork give the session a new id, under which what cockpit kept of the title goes on.
///
/// [`whose`](crate::name::whose) says whose a title is.
///
/// - No title, or cockpit's: the session gets the pane's name. Claude Code takes none at a
///   `/clear`, whose next prompt gives it. A name cockpit made waits for the title Claude Code generates,
///   which ends with a name, as the pane's description comes from it (#3112).
/// - One the user gave and cockpit has met: it stays until the user names the pane in tmux.
/// - A new one of the user's names the pane. At a fork it is an old one, and so it is at a resume, where
///   it leaves a name of the user's and one that a restart or a restore kept. One that is not known, in a
///   session that ran before, leaves a name of the user's too, as that can be the later one.
/// - At a resume, a pane with no name gets the title, whosever it is: the end of the claude took it off.
pub fn retitle(ev: &HookEvent<'_>, seen: &Seen, had: &Had) -> Option<crate::name::Retitle> {
    use crate::name::{Retitle, Whose, joined, kept, met, same, whose};
    let (source, title) = match &ev.body {
        Body::SessionStart(e) => (e.source.filter(|s| *s != "compact")?, &e.title),
        Body::UserPromptSubmit(e) => ("", &e.title),
        _ => return None,
    };
    let sid = seen.sid.as_deref()?;
    let from = if matches!(source, "clear" | "fork") {
        had.cur.as_str()
    } else {
        sid
    };
    let kept = kept(&had.titled, from);
    let named = named(seen, had);
    let name = if named == Named::No { "" } else { &had.role };
    let users = matches!(named, Named::User(_));
    let give = || Retitle::give(sid, name).filter(|_| source != "clear");
    let go_on = || (from != sid && !kept.is_empty()).then(|| Retitle::keep(sid, kept.into()));
    let title = match title {
        // a /clear may say no title of a session that still has one
        Title::Unread => return go_on(),
        Title::No if named == Named::Cockpits && had.title.is_empty() => return go_on(),
        Title::No => return give().or_else(go_on),
        Title::Is(t) => t,
    };
    let bare = source == "resume" && name.is_empty();
    let alike = same(&joined(title)) == same(name);
    let take = match whose(title, kept) {
        Whose::Cockpits if bare => return Some(Retitle::back(sid, kept)),
        Whose::Cockpits => return give().filter(|_| name != kept).or_else(go_on),
        Whose::Met if !bare => return give().filter(|_| users && kept != met(title, name)).or_else(go_on),
        _ if source == "fork" => false,
        _ if source == "resume" => bare || !(users || alike || had.role_by == KEPT),
        Whose::Unknown if source != "startup" => !users,
        _ => !(users && alike),
    };
    Some(if take {
        Retitle::take(sid, title, name)
    } else {
        Retitle::keep(sid, met(title, name))
    })
}

/// #3064: the pane's description once [`calls`] are made for `seen`, by its rule
/// ([`described`](crate::name::described)), as a hand can set the option. None with no mark, too.
pub fn desc(seen: &Seen, had: &Had) -> Option<String> {
    let kept = !had.desc_by.is_empty() && stays(seen, &had.desc_by);
    kept.then(|| crate::name::described(&had.desc).ok()).flatten()
}

/// #3439: the numbers the pane holds that the conversation of `seen` named.
pub fn numbers(seen: &Seen, had: &Had) -> Option<Numbers> {
    Numbers::parse(&had.numbers).filter(|n| n.of(seen.sid.as_deref().unwrap_or(&had.cur)))
}

/// #3112: the pane's description as cockpit's fill asks for it. One with no mark was set by hand, and stays.
pub fn held(seen: &Seen, had: &Had) -> crate::name::Desc {
    use crate::name::Desc;
    if had.desc.is_empty() || (!had.desc_by.is_empty() && !stays(seen, &had.desc_by)) {
        Desc::None
    } else if had.desc_auto {
        Desc::Cockpits(had.desc.clone())
    } else {
        Desc::Given
    }
}

/// The folder the pane works in: the hook's when it moved, else the one the pane's two options name.
pub fn folder(seen: &Seen, had: &Had) -> String {
    use crate::data::workdir::{Candidates, choose};
    match &seen.dir {
        Some(d) if *d != had.seen => d.clone(),
        _ => choose(&Candidates::from_options(&had.was, &had.seen)).dir,
    }
}

/// #3064: the marks of the branch the pane's description was written on and of the one its folder is on
/// now ([`folder`]), when both are known and differ.
pub fn moved(seen: &Seen, had: &Had) -> Option<(String, String)> {
    let was = Some(&had.desc_branch).filter(|m| m.len() == 16 && m.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let now = crate::name::branch_mark(&folder(seen, had))?;
    (now != *was).then(|| (was.clone(), now))
}

/// Whether the pane's description was written, and last reminded of, [`DESC_OLD`](crate::name::DESC_OLD) or more ago
/// at `now`. One with no time, as after a restore, is old.
pub fn old(had: &Had, now: u64) -> bool {
    had.desc_at
        .parse::<u64>()
        .map_or(true, |at| now.saturating_sub(at) >= crate::name::DESC_OLD)
}

/// The folder a @cockpit_dir_before record names, read by the form [`calls`] writes (#323, #2112):
/// `Some(Some(d))` for "=" and a folder, `Some(None)` for "=" alone, and `None` for a value
/// that is no record, as an unset option reads.
pub fn record(v: &str) -> Option<Option<&str>> {
    v.strip_prefix('=').map(|d| Some(d).filter(|d| !d.is_empty()))
}

/// The tmux calls, in order, for `seen` on `pane` after the read `had`. `full` is false for a
/// Stop: the id alone, with no folder and no record. `folder` names a folder the hook
/// saw ([`crate::data::folder_name`] at the edge). The list says what each write is, and the
/// #2774 paragraph below the order they go in.
///
/// - @cockpit_dir_before (#323), the folder as this session found it, which the pane-state plugin
///   puts back at SessionEnd ([`record`]): written once, by the first hook with none. "=" and the
///   value, so an empty folder is a record too.
/// - A new id (#315, #1691): the old transcript, start folder and count of messages dropped, which are not its own
///   (/clear, --resume), then the id, then the folder as @cockpit_resume_dir, so the pane never
///   has one session's folder with another's id. Last, @cockpit_layout_bump, so the new session
///   is in a layout save a second later. The numbers another conversation named go too ([`NUMBERS`], #3439). Those the
///   new id named stay: a restart takes the id off the pane before the same one comes back, and a restored pane has none.
/// - A launch of the id the pane holds ([`Seen::launch`], #2077), as `claude --resume` in the
///   pane that ran that session: its folder as @cockpit_resume_dir, then the bump, at each
///   launch, so a pane whose id was saved with no folder gets one. A launch with no folder
///   writes neither. Any other hook with the same id writes neither: every set-option redraws.
/// - @cockpit_dir and @cockpit_cwd when the agent moved or a new session began, not on every
///   prompt: an agent driving a hand-made worktree with `git -C` sets it itself (#323). With
///   @cockpit_cwd, in its call, @cockpit_folder (#2116): `folder`'s name for the new folder, which
///   the tab, the border and the board show for an agent with no session name. One call, so a
///   move makes no more calls than before.
/// - @cockpit_transcript.
/// - At a SessionStart of a claude process other than the one @cockpit_claude_pid names
///   ([`Seen::claude`], #2290), as after a crash with no SessionEnd, or at a prompt or a Stop of
///   one that `fg` brought back in front of another, whose id is new to the pane (#2969): the
///   account mod's bill, its file, its mark and what it said ([`crate::data::BILL`]) dropped, as they were written for the
///   claude before, but for a loaded mark that names this claude (#2646): its mod may
///   write that mark before this SessionStart runs, and it is that claude's own. A new session in a pane with no bill gets
///   the mark of one with no answer yet ([`crate::data::unanswered`], #3238) in place of the last unset, so its first answer
///   counts. A mark dropped at
///   a prompt is written again by this claude's mod at its next model request. Then
///   @cockpit_claude_pid, or its unset for a SessionStart that names none,
///   which keeps no bill either: it cannot be the claude the bill was for. A /clear, /resume or
///   compact in the same process names the same one and writes neither, so the bill holds.
/// - [`SOCKET`](crate::msg::SOCKET) (#3406) at a SessionStart and a prompt, when it is not the pane's already: a restart changes it, and
///   a claude that ran before cockpit kept it has none until its next prompt.
/// - [`SANDBOXED`] (#3043) as `seen.trace` has it, unset for an empty one, when that changes it.
/// - An agent's name of the pane goes with its mark ([`BY`](crate::name::BY)), or its mark becomes this claude,
///   by [`stays`]' rule, and so do its description and that one's mark ([`DESC_BY`](crate::name::DESC_BY), #3064).
/// - @cockpit_agent_cmd (#3009), when `seen.cmd` names another than the stored one.
/// - When the hook names its claude (`seen.claude`), the unset of
///   [`RESTARTED`] when it is set, whatever process it names (#2671): the session plugin's note has read it, and it is read
///   once. A mark a restart left whose claude never started goes at the pane's next start, and
///   with the pane when it closes.
///
/// A folder's own name or a command that is just `;` would end the tmux command, so it goes through
/// [`crate::branch::semi_esc`].
///
/// #2774: the writes go in two parts, in one tmux call with the state write after them
/// (`panestate::send_with`). tmux expands each option's name as a format whose time limit can cut
/// it: a plain set then fails and drops the rest of the call. So the short writes come first, each
/// twice with `-q` ([`crate::data::twice_q`]): a new id's two unsets and the id, then the bill's
/// unsets and @cockpit_claude_pid, then [`RESTARTED`]'s unset. One call takes one cut, and the other copy lands, so no cut
/// leaves a new claude the bill or the id of the one before. The writes that hold a path come
/// after them, once and plain: @cockpit_resume_dir and the bump, @cockpit_dir_before,
/// @cockpit_dir, @cockpit_cwd with @cockpit_folder, and @cockpit_transcript. A second copy of each
/// would grow the call by every path again, and a SessionStart with a folder of about 2 KB would
/// pass the 16384 bytes tmux's client takes in one command, as a 2235-byte one did. A cut on one
/// of them fails the call, as it did before #2774: it drops the path writes after it and the state
/// write, the dispatcher skips the state's check and the hook fails, which tui.log says. When
/// @cockpit_cwd is lost, the next prompt writes @cockpit_dir and @cockpit_cwd again, as the folder
/// no longer matches it, and the next hook with a transcript writes that again. A cut on
/// @cockpit_folder alone leaves @cockpit_cwd matching, so the name waits for the next move to
/// another folder or new id. @cockpit_resume_dir
/// and the bump, which only a new id or a launch writes, stay lost, so @cockpit_dir_before stands
/// after them, where a cut on it cannot take them too, and before @cockpit_dir. The bump's
/// run-shell is single: a second copy would bump twice, and a cut on it loses only its own bump,
/// never what follows (tmux 3.8, probed). The bump's own set carries -q (`ls_bump` in cockpit.tmux,
/// #2791), so a cut on its option name ends only that set: the seq stays as it was, its save still
/// runs, and the call goes on.
///
/// No read back follows, as accounts switch's does: it would add a tmux call to every hook that
/// writes. What is left is two stalls in one call that cut both copies of one short write: an
/// unset of the bill lost that way leaves the old bill with no word. A pane gone since the event
/// takes the `-q` writes quietly and fails the call at its first plain set, as before.
pub fn calls(pane: &str, seen: &Seen, had: &Had, full: bool, folder: &dyn Fn(&str) -> String) -> Vec<Vec<String>> {
    let set = |opt: &str, v: String| -> Vec<String> {
        crate::data::twice_q(pane, &[(opt, Some(v.as_str()))])
            .into_iter()
            .map(String::from)
            .collect()
    };
    let unset = |opt: &str| -> Vec<String> { crate::data::twice_q(pane, &[(opt, None)]).into_iter().map(String::from).collect() };
    let plain = |opt: &str, v: String| -> Vec<String> { ["set-option", "-p", "-t", pane, opt, v.as_str()].map(String::from).to_vec() };
    let mut c: Vec<Vec<String>> = Vec::new();
    // the short writes, each twice with -q
    let new = seen.sid.as_ref().filter(|s| **s != had.cur);
    if let Some(sid) = new {
        c.push(unset("@cockpit_transcript"));
        c.push(unset("@cockpit_resume_dir"));
        c.push(unset(crate::msg::UNREAD));
        if !had.numbers.is_empty() && numbers(seen, had).is_none() {
            c.push(unset(NUMBERS));
        }
        c.push(set("@cockpit_session", sid.clone()));
    }
    // ahead of the claude: once the pane names that, it has the address too, which crate::msg's `own_as` goes by
    if let Some(socket) = seen.socket.as_ref().filter(|s| **s != had.socket) {
        c.push(set(crate::msg::SOCKET, crate::branch::semi_esc(socket.clone())));
    }
    if let Some(claude) = seen.claude.as_ref().filter(|p| p.as_deref() != Some(had.pid.as_str())) {
        let own = claude.is_some() && crate::data::loaded_claude(&had.mark) == claude.as_deref();
        // a bill, or the mark `held`, is the claude's before or this one's, which nobody can tell apart. A loaded mark
        // with no bill is the login's, also one that a crashed claude left
        let clean = !had.billed && had.mark != "held" && had.restarted.is_none();
        let fresh = new.filter(|_| clean && seen.launch && !seen.resumed);
        for o in crate::data::BILL {
            match fresh {
                _ if own && o == crate::data::BILL_MOD => {}
                Some(sid) if o == crate::data::RL_FROM => c.push(set(o, crate::data::unanswered(sid))),
                _ => c.push(unset(o)),
            }
        }
        c.push(match claude {
            Some(p) => set("@cockpit_claude_pid", p.clone()),
            None => unset("@cockpit_claude_pid"),
        });
    }
    if let Some(t) = seen.trace.filter(|t| *t != had.trace) {
        c.push(if t.is_empty() { unset(SANDBOXED) } else { set(SANDBOXED, t.into()) });
    }
    // each mark is tested again in the write's own call: the user can have named the pane since the read
    for ((by, _), mark) in OWNED.iter().zip([&had.role_by, &had.desc_by]) {
        let who = std::slice::from_ref(mark);
        let own = match &seen.claude {
            _ if mark.is_empty() => continue,
            _ if !stays(seen, mark) => agents_off(pane, by, who),
            Some(Some(me)) if me != mark => if_agents(pane, by, who, &[(by, Some(me))]),
            _ => continue,
        };
        c.push(["if-shell", "-F", "-t", pane, &own.0, &own.1].map(String::from).to_vec());
    }
    if let Some(cmd) = seen.cmd.as_ref().filter(|c| **c != had.stored) {
        c.push(set("@cockpit_agent_cmd", crate::branch::semi_esc(cmd.clone())));
    }
    if had.restarted.is_some() && seen.claude.is_some() {
        c.push(unset(RESTARTED));
    }
    // the writes that hold a path, once and plain, last
    let launched = seen.launch && seen.sid.is_some();
    if new.is_some() || (launched && seen.dir.is_some()) {
        if let Some(d) = &seen.dir {
            c.push(plain("@cockpit_resume_dir", d.clone()));
        }
        c.push(["run-shell", "-C", "#{@cockpit_layout_bump}"].map(String::from).to_vec());
    }
    if full && !had.rec {
        c.push(plain("@cockpit_dir_before", format!("={}", had.was)));
    }
    if let Some(d) = seen.dir.as_ref().filter(|d| **d != had.seen || new.is_some()) {
        c.push(plain("@cockpit_dir", d.clone()));
        let mut cwd = plain("@cockpit_cwd", d.clone());
        cwd.push(";".into());
        cwd.extend(plain("@cockpit_folder", crate::branch::semi_esc(folder(d.as_str()))));
        c.push(cwd);
    }
    if let Some(t) = &seen.tp {
        c.push(plain("@cockpit_transcript", t.clone()));
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    /// The options whose sets hold a path (#2774): each goes once and plain, after the short writes.
    const PATHS: [&str; 6] = [
        "@cockpit_resume_dir",
        "@cockpit_dir_before",
        "@cockpit_dir",
        "@cockpit_cwd",
        "@cockpit_folder",
        "@cockpit_transcript",
    ];

    /// Each call as one line, each set in it as written once. #2774: a set of a [`PATHS`] option
    /// must stand once and plain, and every other set or unset as two equal copies with `-q`
    /// ([`crate::data::twice_q`]), or the test fails here. Any other command, the bump, is one
    /// copy as it is.
    fn argv(c: &[Vec<String>]) -> Vec<String> {
        c.iter()
            .map(|a| {
                let mut cmds = a.split(|w| w == ";");
                let mut out: Vec<String> = Vec::new();
                while let Some(w) = cmds.next() {
                    if w[0] != "set-option" {
                        out.push(w.join(" "));
                        continue;
                    }
                    let path = w.len() == 6 && PATHS.contains(&w[4].as_str());
                    let mut w = w.to_vec();
                    if path {
                        assert_eq!(w[1], "-p", "a path set not plain: {a:?}");
                    } else {
                        assert_eq!(cmds.next(), Some(w.as_slice()), "a short write with no equal second copy: {a:?}");
                        assert!(w[1] == "-pq" || w[1] == "-pqu", "a short write with no -q: {a:?}");
                        w[1] = w[1].replace('q', "");
                    }
                    out.push(w.join(" "));
                }
                out.join(" ; ")
            })
            .collect()
    }

    /// A folder's name as the tests take it: its last part.
    fn name(d: &str) -> String {
        d.rsplit('/').next().unwrap_or(d).into()
    }

    /// #2290: a SessionStart of a claude process other than the one the pane's
    /// @cockpit_claude_pid names drops the account mod's bill, its file, its mark and what it said,
    /// then writes its claude, last. One that names no claude drops the bill and unsets it. The
    /// same process, as at a /clear, writes neither, and any other event leaves both alone. #2671:
    /// a SessionStart unsets the restart mark, the same claude's too, and one that names another
    /// process, so none stays set, and no other event touches it.
    #[test]
    fn a_session_start_of_another_claude_drops_the_bill_and_writes_its_claude() {
        let h = |pid: &str| Had {
            pane_pid: String::new(),
            server: String::new(),
            cmd: String::new(),
            stored: String::new(),
            pid: pid.into(),
            mark: String::new(),
            billed: false,
            cur: ID.into(),
            seen: "/w".into(),
            was: "/w".into(),
            restarted: None,
            rec: true,
            trace: String::new(),
            role: String::new(),
            role_by: String::new(),
            desc: String::new(),
            desc_by: String::new(),
            desc_branch: String::new(),
            desc_at: String::new(),
            role_auto: false,
            desc_auto: false,
            title: String::new(),
            titled: String::new(),
            socket: String::new(),
            numbers: String::new(),
        };
        let with = |claude| Seen {
            sid: Some(ID.into()),
            claude,
            ..Seen::default()
        };
        let drop: Vec<String> = [
            "@cockpit_bill",
            "@cockpit_bill_file",
            "@cockpit_bill_mod",
            "@cockpit_bill_said",
            "@cockpit_rl_from",
        ]
        .map(|o| format!("set-option -pu -t %1 {o}"))
        .to_vec();
        let me = Some(Some("4242:987654".to_string()));
        let want = [drop.clone(), vec!["set-option -p -t %1 @cockpit_claude_pid 4242:987654".into()]].concat();
        assert_eq!(
            argv(&calls("%1", &with(me.clone()), &h(""), true, &name)),
            want,
            "none named before"
        );
        assert_eq!(
            argv(&calls("%1", &with(me.clone()), &h("4343:987654"), true, &name)),
            want,
            "another pid"
        );
        let none = [drop, vec!["set-option -pu -t %1 @cockpit_claude_pid".into()]].concat();
        assert_eq!(argv(&calls("%1", &with(Some(None)), &h("4242:987654"), true, &name)), none);
        assert!(
            calls("%1", &with(me.clone()), &h("4242:987654"), true, &name).is_empty(),
            "the same claude"
        );
        assert!(calls("%1", &with(None), &h("4343:1"), true, &name).is_empty(), "no SessionStart");
        // #3238: a new session in a pane with no bill starts with no answer, and its first one counts
        let start = |had: Had, resumed| {
            let seen = Seen {
                launch: true,
                resumed,
                ..with(me.clone())
            };
            let all = argv(&calls("%1", &seen, &Had { cur: String::new(), ..had }, true, &name));
            all.into_iter().find(|c| c.contains("@cockpit_rl_from")).unwrap()
        };
        let unset = "set-option -pu -t %1 @cockpit_rl_from";
        assert_eq!(start(h(""), false), format!("set-option -p -t %1 @cockpit_rl_from {ID}_0_-_-_-_-"));
        assert_eq!(start(h(""), true), unset, "resumed");
        assert_eq!(start(Had { billed: true, ..h("") }, false), unset, "a bill");
        let marked = |mark: &str| Had {
            mark: mark.into(),
            ..h("4343:1")
        };
        assert_eq!(
            start(marked("loaded 4343:1"), false),
            start(h(""), false),
            "the mod of a crashed claude"
        );
        assert_eq!(start(marked("held"), false), unset, "the mod was held");
        // #2671: the restart mark goes at a SessionStart whatever process it names
        for named in [true, false] {
            let marked = Had {
                restarted: Some(named),
                ..h("4242:987654")
            };
            assert_eq!(
                argv(&calls("%1", &with(me.clone()), &marked, true, &name)),
                ["set-option -pu -t %1 @cockpit_restarted"],
                "{named}"
            );
            assert!(calls("%1", &with(None), &marked, true, &name).is_empty(), "a mark, no SessionStart");
        }
    }
}
