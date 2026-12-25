//! The rules of resuming a Claude Code session in a new pane (#1691 task 2): whether the session
//! runs already, which sessions run, and the command that resumes one. The board's `o`
//! (scripts/cockpit-board `resume)`) calls `running` and `command` through `cockpit-tui resume`,
//! and keeps its own checks on the pane, the split and the notes. No script calls `live`:
//! `scripts/lib/writes.sh`'s `writes_elsewhere` reads `cockpit-tui panes id,session,agent`,
//! whose agent is [`data::runs_agent`], so "a session runs" is still two rules (#1719, #2718).
//! [`in_folder`] is what a pane runs to start a program in a folder (#1796). [`account`] and
//! [`run_as`] are the account a session resumes under, for the board's `o` and a layout restore
//! alike (#1746). [`resume_line`] is the whole line a layout restore's pane runs to resume its
//! session, and `resume restart` ([`restart`]) restarts a pane's claude in that pane and resumes
//! its session there, the board's R (#2671).
use crate::data::{self, LayoutPane, SEP};
use crate::layout::conversation;
use crate::layout::restore::short;
use std::io::{self, Write};

const USAGE: &str = "usage: cockpit-tui resume running <session-id> | resume live | resume command <session-id> <folder> <pane> | resume restart %N [--seen <pid>/<session-id>] [--yes[=text|=background|=dropped]...]";

/// `cockpit-tui resume running <id>`, `resume command <id> <folder> <pane>` and `resume live`:
/// exit 0 done, 1 refused with one line on stderr, 2 usage, which an id that is no session id is
/// too, a folder that is not absolute ([`in_folder`] says why), and a pane that is no pane id.
/// `resume restart` exits as [`restart_main`] says.
pub fn main(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["restart", pane, ref rest @ ..] = a[..] {
        return match crate::fleet::switch_flags(rest, true) {
            Some((seen, yes)) if crate::board::is_pane_id(pane) && seen.is_none_or(pressed_claude) => restart_main(pane, seen, yes),
            _ => usage(),
        };
    }
    let said = match a[..] {
        ["running", id] if crate::board::is_session_id(id) => running(id).map(|p| p.map(|p| format!("{p}\n"))),
        ["live"] => live().map(|ids| Some(ids.iter().map(|i| format!("{i}\n")).collect())),
        ["command", id, folder, pane]
            if crate::board::is_session_id(id) && std::path::Path::new(folder).is_absolute() && crate::board::is_pane_id(pane) =>
        {
            pane_command(id, folder, pane).map(|line| Some(format!("{line}\n")))
        }
        _ => return usage(),
    };
    let printed = match said {
        Ok(line) => io::stdout().write_all(line.unwrap_or_default().as_bytes()),
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: resume: {why}"));
            return 1;
        }
    };
    match printed {
        Ok(()) => 0,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: resume: cannot print: {e}"));
            1
        }
    }
}

fn usage() -> i32 {
    crate::out::err_line(USAGE);
    2
}

/// The pane that runs session `id` now, or `None`. `Err` when tmux or the agent list cannot be
/// read, the list is empty, tmux cut the pane listing at each read, or the listing left out a pane
/// whose row did not parse ([`all_read`]), as no answer is no "not running".
pub(crate) fn running(id: &str) -> Result<Option<String>, String> {
    Ok(running_in(&panes()?, id).map(String::from))
}

/// Every session that runs now, each id once, in the order of its first pane. No script reads it
/// (#1719). `Err` as for [`running`].
pub(crate) fn live() -> Result<Vec<String>, String> {
    Ok(live_in(&panes()?))
}

/// The panes off [`data::layout_panes`], the layout read, which reads a listing tmux's format time
/// limit cut again (#2718): a row cut short read alone would leave out its pane, and a session
/// that runs would read as none, so the board's `o` and a layout restore would resume a second
/// copy of it. Then the agent list's read: while that is unread, [`data::agentish`] names no
/// command an agent's, and while it is empty ([`data::agents_named`], #2066) only a
/// version-shaped one. A listing cut at each read says why and to run it again. A failed call says
/// tmux is not reachable, resume's own rule: "run it again" is no fix for a server that is gone,
/// and the board's `o` and `cockpit-tui resume` name a gone server so. A read that left rows out
/// refuses too ([`all_read`]).
fn panes() -> Result<Vec<LayoutPane>, String> {
    let (panes, left) = data::layout_panes().map_err(|e| match e {
        data::Unlisted::Cut => format!("{e}: run it again"),
        e => e.to_string(),
    })?;
    all_read(panes, left)
}

/// The `panes` of a read that left `left` rows out, when it left none: a pane whose row did not
/// parse may run the session, so a session that runs would read as none. `Err` names the rows as a
/// layout restore does ([`crate::layout::left_out_rows`]).
fn all_read(panes: Vec<LayoutPane>, left: usize) -> Result<Vec<LayoutPane>, String> {
    if left > 0 {
        return Err(format!(
            "the pane listing {}: what runs cannot be told",
            crate::layout::left_out_rows(left)
        ));
    }
    Ok(panes)
}

/// [`running`]'s pick: the first of `panes` whose conversation is `id` ([`conversation`]): the
/// session its pane holds by [`data::session_runs`], the one rule of "a session runs", read with
/// the pane's process tree as a layout save reads it ([`LayoutPane::claude_session`]), else, while
/// its pane holds none, the one its claude's argv resumes, as for a claude a restore just started
/// (#2860).
pub(crate) fn running_in<'a>(panes: &'a [LayoutPane], id: &str) -> Option<&'a str> {
    panes.iter().find(|p| conversation(p) == Some(id)).map(|p| p.id.as_str())
}

/// [`live`]'s ids off `panes` ([`conversation`]): each session id once, in the order of its first
/// pane. An argv's `--resume` value that is no session id is none, as writes.sh would make a file
/// name of it.
fn live_in(panes: &[LayoutPane]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for s in panes.iter().filter_map(conversation).filter(|s| crate::board::is_session_id(s)) {
        if !ids.iter().any(|i| i == s) {
            ids.push(s.to_string());
        }
    }
    ids
}

/// The words that resume session `id`: `run`, its `flags`, then `--resume` and the id, with no
/// `exec`: [`in_folder`] adds it. `None` for anything but a session id
/// ([`crate::board::is_session_id`]), as they go on a command line. The id is hex and dashes,
/// quoted anyway. `run` is the words that run claude under the session's account, [`run_as`],
/// whose `env` execs claude in turn. `flags` are claude's own flags to pass again (a layout
/// restore; none for `o`), each one quoted word, before `--resume`, which ends a flag's list of
/// values.
pub(crate) fn command(id: &str, run: &str, flags: &[String]) -> Option<String> {
    let q = crate::msg::sh_quote;
    let flags: String = flags.iter().map(|f| format!(" {}", q(f))).collect();
    crate::board::is_session_id(id).then(|| format!("{run}{flags} --resume {}", q(id)))
}

/// #1746: the config dir of the account a session ran under, `config` as its pane's hooks
/// recorded it: `@cockpit_cfg`, empty for Claude Code's default under `home`. `Err` says why the
/// session can't resume under it: `account unknown` for `None`, the hooks having recorded no dir,
/// and `account gone` for a dir that is not there, and a settings file that would put an
/// `apiKeyHelper`'s key over the account's sign-in, `managed` holding the managed settings
/// ([`api_key_helper`](data::accounts::api_key_helper), #2606). The one rule for the board's `o` and a layout restore (#1691).
pub(crate) fn account(config: Option<&str>, home: Option<&str>, managed: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let config = config.ok_or("account unknown")?;
    let Some(dir) = data::account_dir(config, home) else {
        return Err(format!("account gone: no HOME for the {} account", data::accounts::MAIN));
    };
    if !dir.is_dir() {
        return Err(format!("account gone: {}", dir.display()));
    }
    data::accounts::api_key_helper(managed, &dir)?;
    Ok(dir)
}

/// #1746: the words that run `claude` under the account whose recorded config dir is `config`,
/// empty for Claude Code's default, with Anthropic profiles read from the empty folder `none`
/// (#2612): [`run_under`](data::accounts::run_under), which says which claude programs it
/// refuses. The one rule for the board's `o` and a layout restore (#1691).
pub(crate) fn run_as(config: &str, claude: &str, none: &std::path::Path) -> Result<String, String> {
    data::accounts::run_under(Some(config).filter(|c| !c.is_empty()), claude, Some(none))
}

/// #1746: what `resume command` reads of the pane it resumes from, in one read, so the account is
/// that of the session it checks: `pane_id`, `@cockpit_session`, `@cockpit_cfg_unseen`, then
/// `@cockpit_cfg`, the config dir last as the free-form field. `display-message -t` does not fail on
/// a pane that is gone: it reads each field empty, so `pane_id` says whether the pane is there.
const ACCOUNT: &str = "#{pane_id}\u{1f}#{@cockpit_session}\u{1f}#{@cockpit_cfg_unseen}\u{1f}#{@cockpit_cfg}";

/// #1746: the line a new pane runs to resume session `id` in `folder` ([`in_folder`]), under the
/// account the session ran under, read off `pane`, the pane it ran in ([`pane_words`]). `Err`
/// says why not, with tmux's words when it gives no answer.
fn pane_command(id: &str, folder: &str, pane: &str) -> Result<String, String> {
    let read = data::tmux_said(&["display-message", "-p", "-t", pane, ACCOUNT]).map_err(|said| format!("cannot read {pane}: {said}"))?;
    let home = std::env::var("HOME").ok();
    let managed = data::accounts::managed_root();
    let none = data::accounts::no_profile(std::env::var("XDG_STATE_HOME").ok().as_deref(), home.as_deref())?;
    let words = pane_words(
        id,
        pane,
        &read,
        home.as_deref(),
        &managed,
        &crate::panel::request::claude_path(),
        &none,
    )?;
    let why = format!("cockpit: not resumed: {folder} is gone or can't be entered");
    Ok(in_folder(folder, &why, &words))
}

/// #1746: the words that resume session `id` off `read`, `pane`'s [`ACCOUNT`]: under the account
/// its hooks recorded for the session, [`data::session_cfg`] (#2003), by [`account`] and
/// [`run_as`], with `claude` the program, `managed` the managed settings' folder and `none` the
/// empty profile folder ([`words_under`]). `Err` when `pane` is gone, when it no longer holds
/// `id`, when its hooks marked the dir unseen, or as [`account`] and [`run_as`] refuse.
fn pane_words(
    id: &str,
    pane: &str,
    read: &str,
    home: Option<&str>,
    managed: &std::path::Path,
    claude: &str,
    none: &std::path::Path,
) -> Result<String, String> {
    let Some(rest) = data::pane_answer(pane, read) else {
        return Err(format!("{pane} is gone"));
    };
    let mut f = rest.splitn(3, SEP);
    let (session, unseen, cfg) = (
        f.next().unwrap_or_default(),
        f.next().unwrap_or_default(),
        f.next().unwrap_or_default(),
    );
    if session != id {
        return Err(format!("the pane no longer holds session {id}"));
    }
    account(data::session_cfg(session, unseen, cfg), home, managed)?;
    words_under(id, cfg, &Ok(Vec::new()), claude, none)?.ok_or_else(|| format!("{id:?} is no session id"))
}

/// #2671: the words that resume session `id` under the account whose recorded config dir is
/// `config`, with `flags` passed again: [`run_as`], then [`command`]. `None` for an id that is no
/// session id. `Err` as [`run_as`] refuses, then for `flags` that could not be kept, in that
/// order. The one chain for the board's `o` ([`pane_words`]), a layout restore and `resume
/// restart` ([`resume_line`]).
fn words_under(
    id: &str,
    config: &str,
    flags: &Result<Vec<String>, String>,
    claude: &str,
    none: &std::path::Path,
) -> Result<Option<String>, String> {
    let run = run_as(config, claude, none)?;
    Ok(command(id, &run, flags.as_ref().map_err(String::clone)?))
}

/// #2671: the line a pane runs to resume session `id` in `folder` with `flags` passed again, under
/// the account whose recorded config dir is `config`, `""` for Claude Code's default, as
/// `accounts start` runs claude, with Anthropic profiles read from the empty folder under the state
/// folder (#2612) that `state` (`XDG_STATE_HOME`) and `home` name
/// ([`no_profile`](data::accounts::no_profile)): [`words_under`], then [`in_folder`],
/// with no message. `None` for an id that is no session id. `Err` for an empty profile folder that
/// cannot be made or holds anything, a claude program `env` cannot run, and for `flags` that
/// could not be kept, never a line without them. A layout restore's ([`crate::layout`]) and
/// `resume restart`'s ([`restart`]).
pub(crate) fn resume_line(
    id: &str,
    config: &str,
    flags: &Result<Vec<String>, String>,
    folder: &str,
    claude: &str,
    state: Option<&str>,
    home: Option<&str>,
) -> Result<Option<String>, String> {
    let none = data::accounts::no_profile(state, home)?;
    let Some(words) = words_under(id, config, flags, claude, &none)? else {
        return Ok(None);
    };
    Ok(Some(in_folder(folder, "", &words)))
}

/// #2671: why `resume restart` did not restart a pane: `Refused`, a refusal with nothing
/// written (exit 1), `Ended`, a resume that failed after the old claude ended (exit 3), or
/// `Unsure`, tmux took the restart, or may still, and whether claude resumed, or whether its pane
/// closes after it, is not known (exit 4).
#[derive(Debug, PartialEq)]
enum Unrestarted {
    Refused(String),
    /// the old claude is ended and the new one ended before it showed: the session did not resume
    Ended(String),
    Unsure(String),
}

impl From<String> for Unrestarted {
    fn from(why: String) -> Self {
        Unrestarted::Refused(why)
    }
}

/// #2671: `cockpit-tui resume restart %N`, after `--seen <pid>/<session-id>` if given
/// ([`pressed_claude`]), with a plain `--yes`, or any of `--yes=text`, `--yes=background` and
/// `--yes=dropped`: exit 0 restarted, with [`restart`]'s line on stdout, 1 refused with nothing
/// written, 3 did not resume (the old claude ended, and the new one ended before it showed), 4 not
/// known, each with one line on stderr.
fn restart_main(pane: &str, seen: Option<&str>, yes: data::Yes) -> i32 {
    match restart(pane, seen, yes) {
        Ok(said) => {
            crate::out::line(said);
            0
        }
        Err(Unrestarted::Refused(why)) => {
            crate::out::err_line(format_args!("cockpit-tui: resume: {why}"));
            1
        }
        Err(Unrestarted::Ended(why)) => {
            crate::out::err_line(format_args!("cockpit-tui: resume: {why}"));
            3
        }
        Err(Unrestarted::Unsure(why)) => {
            crate::out::err_line(format_args!("cockpit-tui: resume: {why}"));
            4
        }
    }
}

/// #2671: restarts pane `pane`'s claude in the same pane and resumes its session there, in the
/// session's start folder, under the account its hooks recorded, with the flags a layout save
/// keeps ([`resume_line`]). `yes` is what the person said yes to: a background command
/// [`Pane::busy`](data::Pane::busy) doubts and unsent or queued text, as for the switch
/// (#2673), and what the resume starts the claude without that changes its session (`dropped`).
/// `seen` is the claude the board showed when the person pressed R (`--seen`, [`pressed_claude`]).
///
/// Before any write it refuses a pane that is gone, runs no claude (as one whose claude ended) or a
/// job's session, holds no session id, whose subagents cannot be read, whose claude is not the one
/// its hooks named in `@cockpit_claude_pid` (one started with its hooks off may hold another
/// conversation), that the one idle rule holds, whose row a layout save cannot read, that the
/// account mod bills, whose session runs in another pane too, and as the account ([`account`]), the
/// start folder ([`folder_reason`](crate::layout::restore::folder_reason)), the transcript and the
/// flags ([`check_flags`](crate::layout::restore::check_flags)) refuse, in that order. Then, after
/// all that no yes moves, one that may lose what `yes` does not cover
/// ([`hand_yes`](crate::fleet::hand_yes)), in one refusal: a background command, unsent or queued
/// text, and what its resume would go without that changes its session, a flag, bypassPermissions
/// or a login, provider or base URL variable named by its name
/// ([`Resumed::changes`](crate::layout::Resumed)). Every other variable it goes without is named
/// in its line alone. Right before the write it reads the pane again ([`data::unchanged`]), that
/// it runs the claude `seen` names, or with none the claude its first read saw, its
/// account too.
///
/// The write is one tmux call: `remain-on-exit failed`, so a resume that claude ends in an error
/// keeps its pane and its words, then [`respawn_args`], whose line prints one empty line before
/// claude starts, so the line tmux draws on a dead pane pushes only that one off, then the unset of
/// the old claude's account mod marks ([`MOD_RECORD`](data::MOD_RECORD)), then
/// [`RESTARTED`](data::RESTARTED) set to the new process's `#{pane_pid}`, which the new claude's
/// start note reads (#2671), all behind the switch's draft gate unless the person said yes to
/// unsent or queued text ([`gated_launch`](crate::fleet::gated_launch)). It then waits up to
/// [`START_WAIT`](crate::layout::restore::START_WAIT) for the pane's new claude, which its
/// SessionStart names in `@cockpit_claude_pid` (hook/session.rs): set, and not the claude the pane
/// ran. `@cockpit_session` is no sign, as the resume keeps it. Then it unsets `remain-on-exit`, so
/// a later exit of that claude closes the pane as before. A pane that died first failed, and says
/// claude's exit status or signal, and one that closed did not resume ([`awaited`]). `Ok` says what
/// was done, and what the resume left out.
fn restart(pane: &str, seen: Option<&str>, yes: data::Yes) -> Result<String, Unrestarted> {
    use data::{Asker, Seen, Verdict};
    let found = data::accounts::read()?;
    // an ended claude's pane is no agent's: restart_read gives none for it (row_pane)
    let read = data::restart_read(pane, &found.accounts)
        .filter(|r| data::agentid::is_claude(&r.pane.cmd, true))
        .ok_or_else(|| format!("{pane} is gone or runs no claude, so there is nothing to restart"))?;
    let p = &read.pane;
    if !p.job.is_empty() {
        return Err(format!("{pane} shows a background job's session, not a claude of its own, so there is nothing to restart").into());
    }
    let id = p.sess.clone();
    if !crate::board::is_session_id(&id) {
        return Err(format!("{pane} holds no session id, so there is nothing to resume").into());
    }
    // #1984: nothing in this process reads subagents before restart_read, so the reason is its
    // read's
    if let Some(why) = data::subagents::take_unread() {
        return Err(format!("{pane} was not restarted, as cockpit cannot tell whether its background subagents still run: {why}").into());
    }
    let refused = |why: &str| format!("{pane} was not restarted: {why}");
    // the session the pane's hooks recorded is its claude's only while that claude is the one its
    // SessionStart named: a claude started with its hooks off writes neither, and a restart would
    // end it to resume another conversation
    let claude = crate::layout::pane_read("restart read", pane, "#{@cockpit_claude_pid}")
        .map_err(|said| refused(&format!("tmux did not say which claude it runs: {said}")))?
        .ok_or_else(|| format!("{pane} is gone or runs no claude, so there is nothing to restart"))?;
    let Some(same) = data::runs_named(&p.pid, &claude) else {
        return Err(refused(&format!(
            "its claude process cannot be read, so cockpit cannot tell whether it holds session {}",
            short(&id)
        ))
        .into());
    };
    if !same {
        return Err(refused(&format!(
            "its claude is not the claude its hooks last named, as with a claude started with its hooks off, so session {} may not be its conversation",
            short(&id)
        ))
        .into());
    }
    let by = Asker::Person { yes };
    let doubt = match p.busy(by) {
        Verdict::Busy(busy) => return Err(crate::fleet::busy_line(pane, busy, "restart").into()),
        Verdict::Ask(doubt) => Some(doubt),
        Verdict::Free => None,
    };
    let layout = read
        .layout
        .as_ref()
        .ok_or_else(|| refused("tmux's row of it is not one a layout save reads"))?;
    let resumed = crate::layout::resume_flags(layout).map_err(|why| refused(&why))?;
    if !read.bill.is_empty() {
        return Err(refused(&bill_why(&read.bill)).into());
    }
    if let Some(other) = elsewhere(&panes()?, &id, pane) {
        return Err(refused(&format!("its session {} runs in {other} too", short(&id))).into());
    }
    let home = std::env::var("HOME").ok();
    let dir = account(layout.cfg.as_deref(), home.as_deref(), &data::accounts::managed_root()).map_err(|why| refused(&why))?;
    let folder = layout
        .resume_dir
        .clone()
        .ok_or_else(|| refused("its hooks recorded no start folder for its session"))?;
    if let Some(why) = crate::layout::restore::folder_reason(&folder, false) {
        return Err(refused(&why).into());
    }
    if !data::transcript::transcript_in(&dir, &id, &folder).is_some_and(|t| t.is_file()) {
        return Err(refused(&format!("no transcript of {} for {folder}", short(&id))).into());
    }
    let flags = Ok(resumed.args);
    crate::layout::restore::check_flags(&flags).map_err(|why| refused(&why))?;
    let left_out = resumed.left_out;
    let state = std::env::var("XDG_STATE_HOME").ok();
    let config = layout.cfg.as_deref().unwrap_or_default();
    let line = resume_line(
        &id,
        config,
        &flags,
        &folder,
        &crate::panel::request::claude_path(),
        state.as_deref(),
        home.as_deref(),
    )
    .map_err(|why| refused(&why))?
    .ok_or_else(|| refused(&format!("{id:?} is no session id")))?;
    // #2673: a yes to each thing the restart may lose, the switch's own rule, and to what changes
    // the session that the resume drops, all in one refusal, after every refusal no yes moves, so
    // a person who says yes is not refused for another reason after all
    let state_seen = crate::fleet::hand_yes(pane, by, doubt, &resumed.changes, "restart")?;
    data::unchanged(
        pane,
        data::Act::Restart,
        &[
            // the board's claude at the key press, else this restart's first read
            Seen::Claude(seen.map_or_else(|| data::claude_id(p), str::to_string)),
            Seen::Idle { by, free: doubt.is_none() },
            Seen::Account(read.on.clone()),
        ],
    )?;
    let mut args: Vec<String> = ["set-option", "-p", "-t", pane, "remain-on-exit", "failed", ";"]
        .map(String::from)
        .to_vec();
    // tmux(1): remain-on-exit-format is "the text shown at the bottom of exited panes when
    // remain-on-exit is enabled". tmux 3.8's server_destroy_pane (server-fn.c:402-411) moves the
    // cursor to the pane's last line and writes a linefeed there before it draws that text, which
    // scrolls the screen's top line into the history: a claude that printed one line and exited
    // would show only "Pane is dead". The empty line printed first is the one that goes, so
    // claude's words and tmux's line both stay in view. The cost: one empty line above claude
    // after a good restart.
    // tmux runs the line with its default shell, and fish, dash, bash and zsh each read `echo;`
    // alike, as they read the rest of the line ([`in_folder`]).
    args.extend(respawn_args(pane, &folder, &format!("echo; {line}")));
    // the account mod's marks were the old claude's: a new claude's mod writes its own at its
    // start, after this call, and one with no mod leaves none that names the old claude
    for o in data::MOD_RECORD {
        args.extend([";", "set-option", "-pqu", "-t", pane, o].map(String::from));
    }
    // #2671: after the respawn, in its call and behind its gate, the new process's id, so the mark
    // holds for that one process. tmux expands #{pane_pid} when the set runs, after the respawn
    // forked. Twice with -q, as data::twice_q does: a cut set fails quietly, and a cut value is
    // empty, which matches no process.
    for _ in 0..2 {
        args.extend([";", "set-option", "-pqF", "-t", pane, data::RESTARTED, "#{pane_pid}"].map(String::from));
    }
    crate::fleet::gated_launch(pane, by, args, state_seen.as_deref(), "", "restart").map_err(|e| match e.exit() {
        4 => Unrestarted::Unsure(e.to_string()),
        _ => Unrestarted::Refused(e.to_string()),
    })?;
    awaited(pane, &id, &claude)?;
    let left = if left_out.is_empty() {
        String::new()
    } else {
        format!(", without {}", left_out.join(", "))
    };
    Ok(format!("cockpit: {pane} restarted and resumed session {}{left}", short(&id)))
}

/// #2671: [`restart`]'s wait for pane `pane`'s new claude after the respawn, `claude` the
/// `@cockpit_claude_pid` it read before: every [`START_POLL`](crate::layout::restore::START_POLL)
/// for up to [`START_WAIT`](crate::layout::restore::START_WAIT), one read of whether the pane is
/// dead, its exit status or signal and the mark ([`pane_read`](crate::layout::pane_read)). A pane
/// that is gone ends the wait: `remain-on-exit failed` closes it when claude exits 0, so the
/// session did not resume there. A dead pane is a resume that failed: it stays, with claude's
/// words. A mark set and not `claude` is the new claude, and `remain-on-exit` is unset: an unset
/// tmux did not answer in 2 s is said as not known, as it may still land (#2695). An unset
/// mark is no start yet: the new claude's SessionStart may not have written it, and the old
/// claude's SessionEnd unsets the old one. A read tmux cut or did not answer is read again.
fn awaited(pane: &str, id: &str, claude: &str) -> Result<(), Unrestarted> {
    use crate::layout::restore::{START_POLL, START_WAIT};
    let reads = START_WAIT.as_millis() / START_POLL.as_millis();
    for _ in 0..reads {
        std::thread::sleep(START_POLL);
        let field = "#{pane_dead}\u{1f}#{pane_dead_status}\u{1f}#{pane_dead_signal}\u{1f}#{@cockpit_claude_pid}";
        let read = match crate::layout::pane_read("restart wait", pane, field) {
            Ok(Some(read)) => read,
            Ok(None) => {
                return Err(Unrestarted::Ended(format!(
                    "{pane} closed before its new claude showed, so session {} did not resume in it: a claude that exits with status 0 closes its pane",
                    short(id)
                )));
            }
            Err(_) => continue,
        };
        let mut f = read.splitn(4, SEP);
        let mut next = || f.next().unwrap_or("");
        let (dead, status, signal, now) = (next(), next(), next(), next());
        if dead == "1" {
            let ended = if status.is_empty() && !signal.is_empty() {
                format!("was killed by signal {signal}")
            } else {
                format!("exited with status {status}")
            };
            return Err(Unrestarted::Ended(format!(
                "{pane} did not resume {}: claude {ended}. The pane stays open with claude's words: read them, then close it with x on the board",
                short(id)
            )));
        }
        if !now.is_empty() && now != claude {
            return data::tmux_write_said(&["set-option", "-pu", "-t", pane, "remain-on-exit"])
                .map(drop)
                .map_err(|e| {
                    let said = e.named_as(
                        "whether tmux unset its remain-on-exit is not known, so a later exit of its claude may leave the pane open",
                        |e| format!("tmux did not unset its remain-on-exit, so a later exit of its claude leaves the pane open: {e}"),
                    );
                    Unrestarted::Unsure(format!("{pane} resumed {}, but {said}", short(id)))
                });
        }
    }
    let secs = START_WAIT.as_secs();
    Err(Unrestarted::Unsure(format!(
        "{pane} showed no new claude in {secs} s, so whether it resumed {} is not known. Look at the pane: claude's own screen means it resumed. An error there means it did not, and the pane stays open with it until you close it with x on the board",
        short(id)
    )))
}

/// #2671: why [`restart`] refuses a pane the account mod bills to `bill`, and the board's R too.
pub(crate) fn bill_why(bill: &str) -> String {
    format!("the account mod bills it to {bill}, and a restart would end that bill, so it would run on its login account")
}

/// #2671: whether `s`, `resume restart`'s `--seen`, is a claude as [`claude_id`](data::claude_id)
/// names one: the pane's process id, `/`, and a session id.
fn pressed_claude(s: &str) -> bool {
    s.split_once('/')
        .is_some_and(|(pid, id)| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) && crate::board::is_session_id(id))
}

/// #2671: a pane of [`panes`] other than `pane` whose conversation is `id` too ([`conversation`],
/// #2860).
fn elsewhere(panes: &[LayoutPane], id: &str, pane: &str) -> Option<String> {
    panes
        .iter()
        .find(|p| p.id != pane && conversation(p) == Some(id))
        .map(|p| p.id.clone())
}

/// #1725, #2671: respawn-pane's arguments that restart `pane` with `line` in its place: `-k` ends
/// what the pane runs, and `line` runs in `folder` (`#` doubled, as tmux reads `-c` as a format).
/// The pane keeps its id.
pub(crate) fn respawn_args(pane: &str, folder: &str, line: &str) -> Vec<String> {
    let at = crate::branch::fesc(folder);
    ["respawn-pane", "-k", "-t", pane, "-c", at.as_str(), line]
        .map(String::from)
        .to_vec()
}

/// What a pane runs to start the program `words` in `folder` (#1796): `/bin/sh` enters the
/// folder, then execs the program. tmux's `-c` alone can start a pane elsewhere and say nothing:
/// in HOME for a folder it can't enter, and in tmux 3.8 in the server's own folder, when that was
/// deleted, whatever `-c` says. When the `cd` fails, the program never runs and the line exits 1,
/// which closes the pane. The board's `o` keeps its pane until a key closes it (#1737).
/// A `message` that is not empty is then drawn on each attached client until a key is pressed,
/// by `tmux display-message -d 0 -l`. That needs `tmux` on the pane's PATH, and TMUX, which tmux
/// sets in every pane, so it reaches the pane's own server. `-l` still draws `##` as `#`, so each
/// `#` is doubled, and a control character is dropped, as [`crate::store::shown`] drops it
/// ([`crate::pick::clean`]). A message must not start with `-`, which tmux reads as a flag.
///
/// `exec` twice: tmux runs the line as `<default-shell> -c`, and a shell that forks its last
/// command (dash) would stay the pane's process, so the pane would read sh, no agent to
/// [`running`] (#895). `/bin/sh` by its path, as the guard is POSIX sh whatever the default shell
/// is. The guard holds no `'` and no `\`, so fish, dash, bash and zsh read the line alike.
/// `folder` and `message` are each one [`crate::msg::sh_quote`] word, and `words` are shell
/// words already, each value quoted. `folder` is absolute: `cd` finds a relative one from where
/// tmux started the shell, takes `-` for OLDPWD, and in dash takes an empty one for `.`.
pub(crate) fn in_folder(folder: &str, message: &str, words: &str) -> String {
    let q = crate::msg::sh_quote;
    let message = crate::pick::shown_text(message);
    format!("exec /bin/sh -c {} sh {} {} {words}", q(GUARD), q(folder), q(&message))
}

/// [`in_folder`]'s guard: `$1` the folder, `$2` the message, then the program and its words.
const GUARD: &str = r#"cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@""#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::accounts::STRIPPED;

    // the tests' write of a fake to exec (#2698)
    mod exec {
        include!("../tests/fake/exec.rs");
    }

    const ID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

    #[test]
    fn the_command_resumes_a_session_id_and_nothing_else() {
        assert_eq!(
            command(ID, "claude", &[]).as_deref(),
            Some("claude --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
        let unset = format!("env {STRIPPED} -u CLAUDE_CONFIG_DIR 'claude'");
        for bad in [
            "",
            "x",
            "0B5E7C1A-3F2D-4E8B-9A6C-1D2E3F4A5B6C",
            "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c; rm",
        ] {
            assert_eq!(command(bad, "claude", &[]), None, "{bad:?}");
            assert_eq!(command(bad, &unset, &[]), None, "{bad:?}");
        }
    }

    /// A restore resumes through the words that run claude under the saved account
    /// ([`crate::data::accounts::run_under`]).
    #[test]
    fn the_resume_command_runs_the_words_it_is_given() {
        let unset = format!("env {STRIPPED} -u CLAUDE_CONFIG_DIR 'claude'");
        let want = format!("{unset} --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'");
        assert_eq!(command(ID, &unset, &[]).as_deref(), Some(want.as_str()));
    }

    /// Each flag a restore passes again is one quoted word, after the run words and before
    /// `--resume`, so no flag's list of values takes it or the id.
    #[test]
    fn the_resume_command_quotes_each_flag_before_resume() {
        let flags = ["--add-dir", "/a b", "--add-dir", "/it's", "--tools", ""].map(String::from);
        assert_eq!(
            command(ID, "claude", &flags).as_deref(),
            Some(r"claude '--add-dir' '/a b' '--add-dir' '/it'\''s' '--tools' '' --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
    }

    /// A folder of its own under the temp dir, removed when it drops.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let d = std::env::temp_dir().join(format!("cockpit-resume-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join(".claude")).unwrap();
            std::fs::create_dir_all(d.join(".claude-2")).unwrap();
            Scratch(d)
        }

        fn at(&self, name: &str) -> String {
            self.0.join(name).display().to_string()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// #1746: a session resumes under the dir its hooks recorded, an empty one being Claude Code's
    /// default under HOME. None recorded is an unknown account, and a dir that is not there, or a
    /// default with no HOME, is a gone one. #2606: a dir whose settings set apiKeyHelper is refused,
    /// main's `~/.claude` too, and so is any account under a managed drop-in that sets it.
    #[test]
    fn a_session_resumes_under_the_account_its_hooks_recorded_or_says_why_not() {
        let s = Scratch::new("account");
        let home = s.0.display().to_string();
        let h = Some(home.as_str());
        let m = &s.0.join("managed");
        assert_eq!(account(Some(""), h, m), Ok(s.0.join(".claude")));
        assert_eq!(account(Some(&s.at(".claude-2")), h, m), Ok(s.0.join(".claude-2")));
        assert_eq!(account(None, h, m), Err("account unknown".into()));
        assert_eq!(
            account(Some(&s.at(".claude-9")), h, m),
            Err(format!("account gone: {}", s.at(".claude-9")))
        );
        assert_eq!(account(Some(""), None, m), Err("account gone: no HOME for the main account".into()));
        let none = std::path::Path::new("/s/anthropic-none");
        let set = format!("env {STRIPPED} 'CLAUDE_CONFIG_DIR=/h/.claude-2' 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none' 'claude'");
        assert_eq!(run_as("/h/.claude-2", "claude", none), Ok(set));
        let unset = format!("env {STRIPPED} -u CLAUDE_CONFIG_DIR 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none' 'claude'");
        assert_eq!(run_as("", "claude", none), Ok(unset));
        std::fs::write(s.0.join(".claude-2/settings.json"), r#"{"apiKeyHelper":"x"}"#).unwrap();
        let why = format!(
            "{}/settings.json sets apiKeyHelper, whose key outranks the account's sign-in",
            s.at(".claude-2")
        );
        assert_eq!(account(Some(&s.at(".claude-2")), h, m), Err(why));
        std::fs::write(s.0.join(".claude/settings.json"), r#"{"apiKeyHelper":"x"}"#).unwrap();
        let main = format!(
            "{}/settings.json sets apiKeyHelper, whose key outranks the account's sign-in",
            s.at(".claude")
        );
        assert_eq!(account(Some(""), h, m), Err(main));
        std::fs::remove_file(s.0.join(".claude/settings.json")).unwrap();
        std::fs::create_dir_all(m.join("managed-settings.d")).unwrap();
        let part = m.join("managed-settings.d/50-auth.json");
        std::fs::write(&part, r#"{"apiKeyHelper":"x"}"#).unwrap();
        let managed = format!(
            "{} sets apiKeyHelper, whose key outranks the account's sign-in",
            crate::store::shown(&part)
        );
        assert_eq!(account(Some(""), h, m), Err(managed));
    }

    /// #1746: the words `o` resumes with, off the pane's id, session id, unseen mark and config dir,
    /// the dir last and whole. Only a pane that is there and still holds the id resumes; a mark of
    /// unseen, a dir that is gone and a claude program `env` cannot run each say why not.
    #[test]
    fn o_resumes_under_the_pane_s_recorded_account_and_says_why_not() {
        let s = Scratch::new("pane");
        let home = s.0.display().to_string();
        let read = |session: &str, unseen: &str, cfg: &str| format!("%5\u{1f}{session}\u{1f}{unseen}\u{1f}{cfg}\n");
        let m = s.0.join("managed");
        let none = std::path::Path::new("/s/anthropic-none");
        let words = |r: &str, claude: &str| pane_words(ID, "%5", r, Some(&home), &m, claude, none);
        let resume = format!("--resume '{ID}'");
        let main = format!("env {STRIPPED} -u CLAUDE_CONFIG_DIR 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none' 'claude' {resume}");
        assert_eq!(words(&read(ID, "", ""), "claude"), Ok(main));
        let two = s.at(".claude-2");
        let set = format!("env {STRIPPED} 'CLAUDE_CONFIG_DIR={two}' 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none' 'claude' {resume}");
        assert_eq!(words(&read(ID, "", &two), "claude"), Ok(set));
        assert_eq!(words(&read(ID, "1", &two), "claude"), Err("account unknown".into()));
        assert_eq!(words(&read(ID, "1", ""), "claude"), Err("account unknown".into()));
        let other = "1b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
        let held = format!("the pane no longer holds session {ID}");
        assert_eq!(words(&read(other, "", ""), "claude"), Err(held));
        let away = "%5 is gone".to_string();
        assert_eq!(words(&format!("\u{1f}{ID}\u{1f}\u{1f}\n"), "claude"), Err(away.clone()));
        assert_eq!(words(&format!("%6\u{1f}{ID}\u{1f}\u{1f}\n"), "claude"), Err(away.clone()));
        assert_eq!(words("", "claude"), Err(away));
        let gone = s.at(".claude-9");
        assert_eq!(words(&read(ID, "", &gone), "claude"), Err(format!("account gone: {gone}")));
        let bad = "COCKPIT_CLAUDE \"/o=p/claude\" holds =, which env reads as a setting";
        assert_eq!(words(&read(ID, "", ""), "/o=p/claude"), Err(bad.into()));
        // #2039: "x" is no session id, so session_cfg gives it no dir and its account is unknown
        assert_eq!(
            pane_words("x", "%5", &read("x", "", ""), Some(&home), &m, "claude", none),
            Err("account unknown".into())
        );
    }

    /// #1796: the line for a plain folder and a message: the guard in single quotes, each value
    /// one quoted word, then the program's words as they are.
    #[test]
    fn the_line_enters_the_folder_then_execs_the_words() {
        assert_eq!(
            in_folder("/w/a", "cockpit: x", "claude --resume 'id'"),
            concat!(
                r#"exec /bin/sh -c 'cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"'"#,
                " sh '/w/a' 'cockpit: x' claude --resume 'id'"
            )
        );
    }

    /// A test's own folder, `bin/tmux` a stub that writes its arguments to `bin/tmux.log`, one a
    /// line. A folder named `shut` gets 0755 back as it goes, after a failed assert too, so that
    /// the folder can be removed.
    struct Rig(std::path::PathBuf);

    impl Rig {
        fn new(name: &str) -> Rig {
            let t = std::env::temp_dir().join(format!("cockpit-resume-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&t);
            std::fs::create_dir_all(t.join("bin")).unwrap();
            let rig = Rig(std::fs::canonicalize(&t).unwrap());
            exec::write_exec(&rig.0.join("bin/tmux"), "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.log\"\n");
            rig
        }

        /// The line for `folder` and `message`, run from the rig's folder by `/bin/sh -c`, as tmux
        /// runs a pane's command, with the stub's folder the whole PATH. The program, `/bin/sh` by
        /// its path, prints the folder it runs in, then its words. The exit status and stdout.
        fn run(&self, folder: &str, message: &str) -> (Option<i32>, String) {
            let q = crate::msg::sh_quote;
            let words = ["/bin/sh", "-c", "pwd -P; printf '[%s]' \"$@\"", "prog", "a b", "it's"]
                .map(q)
                .join(" ");
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(in_folder(folder, message, &words))
                .current_dir(&self.0)
                .env_clear()
                .env("PATH", self.0.join("bin"))
                .output()
                .unwrap();
            (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
        }

        /// What the stub tmux was run with, or `None` when it was not run.
        fn tmux(&self) -> Option<String> {
            std::fs::read_to_string(self.0.join("bin/tmux.log")).ok()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(self.0.join("shut"), std::fs::Permissions::from_mode(0o755));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// #1796: the program runs in its folder with its words, for a name that holds a space, `'`,
    /// `$`, `#`, a leading `-` and a trailing newline, given by its full path and as one from the
    /// folder the shell starts in, which a `cd` without `--` would read as options. No tmux runs.
    #[test]
    fn the_program_runs_in_its_folder_with_its_words() {
        let rig = Rig::new("runs");
        let name = "-a b'c$d#e\n";
        let dir = rig.0.join(name);
        std::fs::create_dir(&dir).unwrap();
        let want = format!("{}\n[a b][it's]", dir.display());
        for folder in [dir.display().to_string(), name.to_string()] {
            assert_eq!(rig.run(&folder, "cockpit: x"), (Some(0), want.clone()), "{folder:?}");
        }
        assert_eq!(rig.tmux(), None);
    }

    /// #1796: for a folder that is gone, and one of mode 0000, the program does not run and the
    /// exit is 1. The message goes to tmux, each `#` doubled and the control character dropped;
    /// with none, no tmux runs.
    #[test]
    fn a_folder_the_shell_cannot_enter_runs_nothing_and_shows_the_message() {
        use std::os::unix::fs::PermissionsExt;
        let rig = Rig::new("shut");
        let shown = "display-message\n-d\n0\n-l\ncockpit: x##yz\n";
        let gone = rig.0.join("gone").display().to_string();
        assert_eq!(rig.run(&gone, ""), (Some(1), String::new()), "no message");
        assert_eq!(rig.tmux(), None, "no message, no tmux");
        assert_eq!(rig.run(&gone, "cockpit: x#y\u{7}z"), (Some(1), String::new()));
        assert_eq!(rig.tmux().as_deref(), Some(shown));
        let shut = rig.0.join("shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
        if crate::store::euid() == 0 {
            return; // root enters a mode 0000 folder
        }
        std::fs::remove_file(rig.0.join("bin/tmux.log")).unwrap();
        assert_eq!(rig.run(&shut.display().to_string(), "cockpit: x#y\u{7}z"), (Some(1), String::new()));
        assert_eq!(rig.tmux().as_deref(), Some(shown));
    }

    /// A live pane `id` as the layout read gives it ([`data::layout_panes`]): a claude whose argv is
    /// `argv`, `None` where it cannot be read, and `session` the session its pane holds by
    /// [`data::session_runs`].
    fn listed(id: &str, session: Option<&str>, argv: Option<&[&str]>) -> LayoutPane {
        LayoutPane {
            session: "t".into(),
            window: 0,
            window_name: "w".into(),
            id: id.into(),
            layout: String::new(),
            auto_name: true,
            pane: 0,
            cwd: None,
            runs: data::Runs::Claude(argv.map(|a| a.iter().map(|w| w.to_string()).collect())),
            wrapper: None,
            shell_env: None,
            claude_session: session.map(String::from),
            cfg: None,
            role: String::new(),
            resume_dir: None,
        }
    }

    const OTHER: &str = "1b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

    /// The first pane whose session is the id runs it; a pane that holds none, as a shell, never
    /// does.
    #[test]
    fn running_is_the_first_pane_whose_session_is_the_id() {
        let shell = LayoutPane {
            runs: data::Runs::Other,
            ..listed("%1", None, None)
        };
        let panes = [
            shell,
            listed("%2", Some(OTHER), None),
            listed("%3", Some(ID), None),
            listed("%4", Some(ID), None),
        ];
        assert_eq!(running_in(&panes, ID), Some("%3"));
        assert_eq!(running_in(&panes, OTHER), Some("%2"));
        assert_eq!(running_in(&panes[..2], ID), None);
    }

    /// #2860: a claude a restore just started with `--resume`, whose SessionStart hook has not
    /// marked its pane, runs the conversation its argv names, so `o` names its pane and resumes
    /// nothing. A claude whose argv cannot be read is counted for none, so `o` resumes.
    #[test]
    fn an_unmarked_claude_runs_the_conversation_its_argv_resumes() {
        let resumes = ["claude", "--resume", ID];
        assert_eq!(running_in(&[listed("%5", None, Some(&resumes[..]))], ID), Some("%5"));
        assert_eq!(running_in(&[listed("%5", None, None)], ID), None);
        assert_eq!(
            elsewhere(&[listed("%1", Some(ID), None), listed("%5", None, Some(&resumes[..]))], ID, "%1").as_deref(),
            Some("%5")
        );
        assert_eq!(elsewhere(&[listed("%1", Some(ID), None)], ID, "%1"), None);
    }

    /// #2860: once its hook marked the pane, the mark wins: after a `/clear` the argv still names
    /// the conversation before.
    #[test]
    fn a_marked_claude_runs_its_mark_not_its_argv() {
        let cleared = [listed("%6", Some(OTHER), Some(&["claude", "--resume", ID][..]))];
        assert_eq!(running_in(&cleared, ID), None);
        assert_eq!(running_in(&cleared, OTHER), Some("%6"));
    }

    /// `live` reads the same panes: each session id a claude runs, once, in the order of its first
    /// pane, and no `--resume` value that is no session id, as writes.sh makes a file name of it.
    #[test]
    fn live_is_each_session_id_a_claude_runs_once() {
        let panes = [
            listed("%1", None, None),
            listed("%2", Some(ID), None),
            listed("%3", None, Some(&["claude", "--resume", OTHER][..])),
            listed("%4", Some(ID), None),
            listed("%5", None, Some(&["claude", "--resume", "../x"][..])),
            listed("%6", Some(ID), None),
        ];
        assert_eq!(live_in(&panes), [ID, OTHER]);
        assert!(live_in(&[]).is_empty());
    }

    /// A read that left a row out refuses, in a layout restore's words: the pane it left out may
    /// run the session. One that left none gives its panes.
    #[test]
    fn a_read_that_left_rows_out_refuses() {
        assert_eq!(all_read(vec![listed("%1", Some(ID), None)], 0).map(|p| p.len()), Ok(1));
        assert_eq!(
            all_read(vec![listed("%1", Some(ID), None)], 2).map(|p| p.len()),
            Err("the pane listing left out 2 panes whose rows did not parse: what runs cannot be told".to_string())
        );
    }
}
