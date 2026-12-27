//! A pane's own name, its `@cockpit_role` (#1408, #3064): what a name may be, that no two panes
//! hold one, and the write. `cockpit-tui name %N` is the menu's Name this pane, which
//! `scripts/tmux-rename pane` runs on the text the user typed. `cockpit-tui name --own` is the
//! command with which a Claude names its own pane, `cockpit-msg name`.
//!
//! A name an agent set has a mark, [`BY`]. A name with no mark is the user's, and no agent replaces
//! it: so is one from before the mark, or set by hand with `set-option` on a pane with no name. A
//! `set-option` over an agent's name leaves its mark, so that name still counts as the agent's.
//!
//! Every write that depends on whose name a pane holds tests it in its own tmux call ([`if_agents`],
//! [`own`], [`restored`]), as a name can be typed between any read and the write.
use crate::data::{self, ROLE, WriteError, agents};
use crate::store::{Held, hold};
use std::time::Duration;

/// The mark of a name an agent set: that claude, as `@cockpit_claude_pid` names it, or [`KEPT`].
pub(crate) const BY: &str = "@cockpit_role_by";

/// [`BY`] of an agent's name whose claude is about to be resumed in the pane, by a restart
/// (`fleet::gated_launch`) or a layout restore: the claude that resumes takes it over
/// (`hook::session::calls`), and the end of the one before does not match it.
pub(crate) const KEPT: &str = "kept";

/// 1 for a pane whose name was set by the claude its hooks named, as a tmux format, else 0.
pub(crate) const ITS: &str = "#{?#{@cockpit_role_by},#{==:#{@cockpit_role_by},#{@cockpit_claude_pid}},0}";

/// The writes that take a name off with its mark.
pub(crate) const OFF: [(&str, Option<&str>); 2] = [(ROLE, None), (BY, None)];

/// The longest name a user can type, and the longest an agent can give.
const MAX: usize = 32;
const OWN_MAX: usize = 16;

/// How long a call waits for the names' lock: another call holds it for a few tmux calls.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// The one lock under which a pane gets a new name, so two calls at once cannot both take one: a
/// `flock` on the folder of the tmux server's socket, which each caller reaches.
fn lock() -> Result<Held, String> {
    let socket = data::tmux_said(&["display-message", "-p", "#{socket_path}"]).map_err(|e| e.to_string())?;
    let dir = std::path::Path::new(socket.trim_end_matches('\n')).parent();
    let dir = dir.filter(|d| d.is_absolute()).ok_or("tmux did not say where its socket is")?;
    let f = std::fs::File::open(dir).map_err(|e| format!("cannot open the tmux server's folder: {e}"))?;
    hold(f, libc::LOCK_EX, LOCK_WAIT).map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => format!("another call held the names for {} s", LOCK_WAIT.as_secs()),
        _ => format!("cannot lock the names: {e}"),
    })
}

/// Why `name` cannot be a pane's name. tmux reads `:` and `.` in a target as
/// session:window.pane, so they get words of their own. What is left holds nothing a format, a
/// style or a shell reads.
fn refused(name: &str) -> Option<&'static str> {
    let other = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '/');
    if name.contains([':', '.']) {
        Some("has no : or . in it")
    } else if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || name.contains(other) || name.len() > MAX {
        Some("is up to 32 letters, digits, - _ or /, from a letter or digit")
    } else {
        None
    }
}

/// `name` as two names are compared: small letters, with no space, `-` or `_`.
pub(crate) fn same(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// How a message names `pane`, or "the pane" when tmux cannot say, as `label_ask` in
/// scripts/lib/label.sh.
fn label(pane: &str) -> String {
    data::label_of(pane).map_or_else(|_| "the pane".into(), |l| l.spelled("·"))
}

/// The test and the body, for `if-shell -F`, of the writes `sets` on `pane` that are only for an
/// agent's name: they are made while its mark ([`BY`]) is one of `who`, read in the same call, so a name
/// the user typed meanwhile stays.
pub(crate) fn if_agents(pane: &str, who: &[String], sets: &[(&str, Option<&str>)]) -> (String, String) {
    // a mark is a pid and a start time, or a word: one a format would read otherwise matches none
    let plain = |m: &&String| m.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':') || *m == CLAUDE_NOW;
    let is = who
        .iter()
        .filter(plain)
        .fold("0".to_string(), |t, m| format!("#{{||:{t},#{{==:#{{{BY}}},{m}}}}}"));
    (format!("#{{&&:#{{{BY}}},{is}}}"), data::twice_q(pane, sets).join(" "))
}

/// The claude the pane's hooks named, as one of [`if_agents`]' marks: tmux reads it at the write.
pub(crate) const CLAUDE_NOW: &str = "#{@cockpit_claude_pid}";

/// Gives `pane`, which a layout restore just made, its saved `name`, an agent's or the user's, and
/// says why not. The names are read again here, under the lock, as a claude can have taken this one
/// since the restore looked. A pane named meanwhile keeps that name.
pub(crate) fn restored(pane: &str, name: &str, agents: bool) -> Result<(), WriteError> {
    let _held = lock().map_err(WriteError::Refused)?;
    let names = data::pane_names().map_err(WriteError::Refused)?;
    if let Some((id, held)) = names.iter().find(|(id, n)| id != pane && same(n) == same(name)) {
        return Err(WriteError::Refused(format!("the name {held} is taken by {}", label(id))));
    }
    // a name set by hand may end in `;`, which tmux would read as the end of the command (#1908)
    let name = crate::branch::semi_esc(name.to_string());
    let (free, keep) = (format!("#{{==:#{{{ROLE}}},}}"), format!("set-option -pq -t {pane} {BY} {KEPT}"));
    let mut args = Vec::new();
    if agents {
        // first, as a name with no mark is the user's
        args.extend(["if-shell", "-F", "-t", pane, &free, &keep, ";"]);
    }
    // -o: refused on a pane that has a name
    args.extend(["set-option", "-po", "-t", pane, ROLE, &name]);
    data::tmux_write_said(&args)
        .map(drop)
        .map_err(|e| e.map_refused(|s| format!("tmux: {s}")))
}

/// Gives `pane` the name the user typed, or takes its name away for an empty one. `Err` is the
/// line that says why not. A name another pane holds is refused, and the line names that pane.
fn typed(pane: &str, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return data::tmux_write_said(&["set-option", "-pu", "-t", pane, ROLE, ";", "set-option", "-pqu", "-t", pane, BY])
            .map(drop)
            .map_err(|e| format!("could not clear the name of {}: {e}", label(pane)));
    }
    if let Some(why) = refused(name) {
        return Err(format!("a pane name {why}: {name}"));
    }
    let failed = |why: String| format!("could not name {} {name}: {why}", label(pane));
    let _held = lock().map_err(failed)?;
    let names = data::pane_names().map_err(failed)?;
    if let Some((id, held)) = names.iter().find(|(id, n)| id != pane && same(n) == same(name)) {
        return Err(format!("the name {held} is taken by {}", label(id)));
    }
    // the mark goes first: one left on a typed name would let the agent replace it
    let mut args = data::twice_q(pane, &[(BY, None)]);
    args.extend([";", "set-option", "-p", "-t", pane, ROLE, name]);
    data::tmux_write_said(&args)
        .map(drop)
        .map_err(|e| format!("could not name {} {name}: {e}", label(pane)))
}

/// `want`, or with a number when one of `taken` is the same name: `Builder` gives `Builder2`, and
/// `Builder1` counts up to `Builder2`. The letters are cut, never the number, to hold [`OWN_MAX`].
fn free(want: &str, taken: &[String]) -> String {
    let held = |n: &str| taken.iter().any(|t| same(t) == same(n));
    if !held(want) {
        return want.to_string();
    }
    let word = want.trim_end_matches(|c: char| c.is_ascii_digit());
    let from: u64 = want[word.len()..].parse().unwrap_or(1);
    (from + 1..)
        .map(|n| {
            let n = n.to_string();
            format!("{}{n}", &word[..word.len().min(OWN_MAX - n.len())])
        })
        .find(|n| !held(n))
        .unwrap_or_default()
}

/// Whether the claude `pid` runs one prompt and ends, `claude -p`. One whose arguments cannot be
/// read counts as not.
pub(crate) fn prints(pid: &str) -> bool {
    data::claude_argv_at(pid).is_some_and(|a| a.iter().take_while(|a| *a != "--").any(|a| a == "-p" || a == "--print"))
}

/// Gives the pane this process runs in the name `want`, for the claude it runs under, and says the
/// name it got ([`free`]). Only the pane's own claude may, the one its hooks named: no nested one, no
/// `claude -p` ([`prints`]). A subagent runs its commands in the same claude with the same
/// environment, so it cannot be told apart here. The write goes only while tmux still reads the
/// same claude and no name of the user's.
fn own(want: &str) -> Result<String, String> {
    if !want.starts_with(|c: char| c.is_ascii_uppercase()) || !want.bytes().all(|b| b.is_ascii_alphanumeric()) || want.len() > OWN_MAX {
        return Err(format!(
            "a name is up to {OWN_MAX} letters and digits, from a capital letter, such as Builder1"
        ));
    }
    let pane = std::env::var("TMUX_PANE").unwrap_or_default();
    if !crate::board::is_pane_id(&pane) {
        return Err("this is no tmux pane, so there is nothing to name".into());
    }
    if !data::acts(data::launch())? {
        return Err("a claude that another agent started does not name the pane".into());
    }
    let pid = agents::claude_pid().ok_or("no Claude Code runs this command, so it names no pane")?;
    if prints(&pid) {
        return Err("a claude -p does not name the pane".into());
    }
    let _held = lock()?;
    let unread = || format!("tmux did not answer for {pane}");
    let read =
        format!("#{{pane_id}}\u{1f}#{{pane_pid}}\u{1f}#{{pid}}\u{1f}#{{@cockpit_claude_pid}}\u{1f}#{{{BY}}}\u{1f}#{{E:@cockpit_own}}");
    let said = data::tmux_said(&["display-message", "-p", "-t", &pane, &read]).map_err(|e| e.to_string())?;
    let said = data::pane_answer(&pane, &said).ok_or_else(unread)?;
    let [shell, server, claude, by, cockpits] = said.split('\u{1f}').collect::<Vec<_>>()[..] else {
        return Err(unread());
    };
    if cockpits == "1" {
        return Err(format!("{pane} is a pane of cockpit's own, which has no name"));
    }
    let me = agents::hook_mark(&agents::proc_root(), &pid, shell, server).ok_or("this claude's process cannot be read")?;
    if claude != me {
        return Err(format!("cockpit's hooks did not name this claude as the one of {pane}"));
    }
    let (mine, others): (Vec<_>, Vec<_>) = data::pane_names()?.into_iter().partition(|(id, _)| *id == pane);
    let held = mine.first().map_or("", |(_, n)| n);
    let users = |n: &str| format!("the user named this pane {n}, so it keeps that name");
    if !held.is_empty() && by.is_empty() {
        return Err(users(held));
    }
    let name = free(want, &others.into_iter().map(|(_, n)| n).collect::<Vec<_>>());
    if name == held {
        return Ok(name);
    }
    let when = format!("#{{&&:#{{==:#{{@cockpit_claude_pid}},{me}}},#{{||:#{{==:#{{{ROLE}}},}},#{{{BY}}}}}}}");
    // the mark first: a name without it would be the user's
    let sets = data::twice_q(&pane, &[(BY, Some(&me)), (ROLE, Some(&name))]).join(" ");
    let body = format!("{sets} ; display-message -p -t {pane} '#{{{ROLE}}}'");
    let got = data::tmux_write_said(&["if-shell", "-F", "-t", &pane, &when, &body]).map_err(|e| e.to_string())?;
    if got.trim_end() == name {
        Ok(name)
    } else {
        Err(format!("{pane} changed meanwhile, so it was not named: run it again"))
    }
}

/// What a session is told of its pane's name when it starts (`msg::start_note`).
#[derive(Debug, PartialEq, Eq)]
pub enum Named {
    No,
    Agent(String),
    User(String),
}

impl Named {
    /// The start note's words, `cmd` the launcher as one shell word. A path that needs no quotes goes
    /// in without them, as a permission rule names it (docs/pickers-and-menus.md). The user's name is
    /// data: it goes in with no backtick and no quote.
    pub(crate) fn words(&self, cmd: &str) -> String {
        let bare = cmd.trim_matches('\'');
        let plain = bare.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
        let cmd = if plain { bare } else { cmd };
        match self {
            Named::No => format!(
                "This pane has no name. When you know your role or your work, run `{cmd} name <Name>`: CamelCase, up to {OWN_MAX} characters, a role first (Builder1), else the work (DockerInstall). Subagents never do this. Rename only when unrelated work begins."
            ),
            Named::Agent(n) => format!(
                "This pane is named {n}. Keep it, and only for unrelated work run `{cmd} name <Name>` (CamelCase, up to {OWN_MAX} characters). Your work has changed only in part? Keep the name."
            ),
            Named::User(n) => format!(
                "The user named this pane \"{}\". Leave the name as it is.",
                crate::pick::clean(n).replace(['`', '"'], "")
            ),
        }
    }
}

/// `cockpit-tui name %N <name>`: 0 once it is set, or cleared for an empty name. 1 with the line
/// for the client on stdout when it is not, and 2 for a usage error. `cockpit-tui name --own <Name>`:
/// 0 with the name the pane got on stdout, 1 with why it got none on stderr.
pub fn main(args: &[String]) -> i32 {
    let [pane, name] = args else { return usage() };
    if pane == "--own" {
        return match own(name) {
            Ok(got) => {
                crate::out::line(got);
                0
            }
            Err(why) => {
                crate::out::err_line(format_args!("cockpit-tui: name: {why}"));
                1
            }
        };
    }
    if !crate::board::is_pane_id(pane) {
        return usage();
    }
    match typed(pane, name) {
        Ok(()) => 0,
        Err(why) => {
            crate::out::line(why);
            1
        }
    }
}

fn usage() -> i32 {
    crate::out::err_line("cockpit-tui: name needs one pane id like %3 or --own, then the name");
    2
}
