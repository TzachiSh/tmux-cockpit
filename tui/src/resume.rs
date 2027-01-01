//! The rules of resuming a Claude Code session in a new pane (#1691 task 2): whether the session
//! runs already, and the command that resumes one. The board's `o`
//! (scripts/cockpit-board `resume)`) calls `running` and `command` through `cockpit-tui resume`,
//! and keeps its own checks on the pane, the split and the notes.
//! `scripts/lib/writes.sh`'s `writes_elsewhere` reads `cockpit-tui panes id,session,runs`,
//! whose runs is [`data::session_runs`], as here (#1719, #2718).
//! [`in_folder`] is what a pane runs to start a program in a folder (#1796). [`account`] and
//! [`run_as`] are the account a session resumes under, for the board's `o` and a layout restore
//! alike (#1746). [`resume_line`] is the whole line a layout restore's pane runs to resume its
//! session, and `resume restart` ([`restart`]) restarts a pane's claude in that pane and resumes
//! its session there, the board's R (#2671).
use crate::data::{self, LayoutPane, SEP};
use crate::layout::conversation;
use crate::layout::restore::short;
use crate::refused::Refused;
use std::io::{self, Write};

const USAGE: &str = "usage: cockpit-tui resume running <session-id> | resume command <session-id> <folder> <pane> [--yes=sandbox] | resume restart %N [--seen <pid>/<session-id>/<claude pid>:<start>] [--yes[=text|=background|=dropped]...]";

/// `cockpit-tui resume running <id>` and `resume command <id> <folder> <pane> [--yes=sandbox]`:
/// exit 0 done, 1 refused, with why on stderr and for `command` the sentence for the person after it
/// ([`Refused::tell`]), 2 usage, which an id that is no session id is
/// too, a folder that is not absolute ([`in_folder`] says why), and a pane that is no pane id.
/// `resume restart` exits as [`restart_main`] says.
pub fn main(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["restart", pane, ref rest @ ..] = a[..] {
        return match crate::fleet::switch_flags(rest, false) {
            Some((seen, yes)) if crate::board::is_pane_id(pane) && seen.is_none_or(pressed_claude) => restart_main(pane, seen, yes),
            _ => usage(),
        };
    }
    let said = match a[..] {
        ["running", id] if crate::board::is_session_id(id) => running(id).map(|p| p.map(|p| format!("{p}\n"))),
        ["command", id, folder, pane, ref yes @ ..]
            if crate::board::is_session_id(id)
                && std::path::Path::new(folder).is_absolute()
                && crate::board::is_pane_id(pane)
                && matches!(yes, [] | ["--yes=sandbox"]) =>
        {
            match pane_command(id, folder, pane, !yes.is_empty()) {
                Ok(line) => Ok(Some(format!("{line}\n"))),
                Err(no) => {
                    no.tell("resume");
                    return 1;
                }
            }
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

/// What a resume says when tmux did not answer, or cut its answer.
pub(crate) const NO_ANSWER: &str = "not resumed, tmux didn't answer. Try again";

/// The refusal for `why` the empty folder in the state folder ([`no_profile`](data::accounts::no_profile)) cannot be used.
pub(crate) fn no_folder(why: String) -> Refused {
    let var = |k: &str| std::env::var(k).ok();
    match crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref()) {
        Some(d) => {
            let dir = crate::store::home_path(&d.join(data::accounts::NO_PROFILE).display().to_string());
            Refused::see_log(why, format!("{dir} can't be used. It must be a folder of your own"))
        }
        None => Refused::new(why, "it has no folder for its data. Set HOME to a full path, then restart tmux"),
    }
}

/// The refusal for `why` no claude can be started, `not` what did not happen: COCKPIT_CLAUDE names no
/// program that a pane's line can run.
pub(crate) fn no_claude(why: String, not: &str) -> Refused {
    Refused::new(why, format!("{not}, COCKPIT_CLAUDE is wrong. Set it to the path of claude"))
}

/// The refusal for `why` a claude cannot start in `folder`: `not` says what did not happen, and `then`
/// what to do once the folder is there again.
pub(crate) fn no_start(why: String, folder: &str, not: &str, then: &str) -> Refused {
    let shown = crate::store::home_path(folder);
    let said = match crate::branch::folder_fault(folder) {
        Some(crate::branch::FolderFault::NoEntry) => {
            format!("nothing done, you can't open {shown}. Allow it with chmod, then try again")
        }
        _ => format!("{not}, its folder is gone: {shown}. Make it again, then {then}"),
    };
    Refused::new(why, said)
}

/// The pane that runs session `id` now, or `None`. `Err` when tmux or the agent list cannot be
/// read, the list is empty, tmux cut the pane listing at each read, or the listing left out a pane
/// whose row did not parse ([`all_read`]), as no answer is no "not running".
pub(crate) fn running(id: &str) -> Result<Option<String>, String> {
    Ok(running_in(&panes()?, id).map(String::from))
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
pub(crate) fn account(
    config: Option<&str>,
    home: Option<&str>,
    managed: &std::path::Path,
    not: &str,
) -> Result<std::path::PathBuf, Refused> {
    let unknown = |why: String| {
        Refused::new(
            why,
            format!("{not}, its account isn't known. Run claude --resume under the right one"),
        )
    };
    let config = config.ok_or_else(|| unknown("account unknown".into()))?;
    let Some(dir) = data::account_dir(config, home) else {
        return Err(unknown(format!("account gone: no HOME for the {} account", data::accounts::MAIN)));
    };
    if !dir.is_dir() {
        let gone = dir.display().to_string();
        return Err(Refused::new(
            format!("account gone: {gone}"),
            format!("{not}, its account's folder is gone: {}", crate::store::home_path(&gone)),
        ));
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
/// that of the session it checks: `@cockpit_session`, `@cockpit_cfg_unseen`,
/// [`SANDBOXED`](data::SANDBOXED) (#3043), then `@cockpit_cfg`, the config dir last as the
/// free-form field. An empty config dir is the main account, and an answer tmux cut there looks the
/// same, so it is read by [`pane_read`](crate::layout::pane_read), whose end mark tells the two apart (#2930).
const ACCOUNT: &str = "#{@cockpit_session}\u{1f}#{@cockpit_cfg_unseen}\u{1f}#{s/\u{1f}/ /:#{@cockpit_sandboxed}}\u{1f}#{@cockpit_cfg}";

/// #1746: the line a new pane runs to resume session `id` in `folder` ([`in_folder`]), under the
/// account the session ran under, read off `pane`, the pane it ran in ([`pane_words`]). `Err`
/// says why not: the pane is gone, or tmux's words when it gives no answer, or that it cut each
/// read.
fn pane_command(id: &str, folder: &str, pane: &str, yes: bool) -> Result<String, Refused> {
    let read = crate::layout::pane_read("account read", pane, ACCOUNT)
        .map_err(|why| Refused::new(format!("cannot read {pane}: {why}"), NO_ANSWER))?
        .ok_or_else(|| Refused::new(format!("{pane} is gone"), "not resumed, that pane is closed already"))?;
    let home = std::env::var("HOME").ok();
    let managed = data::accounts::managed_root();
    let none = data::accounts::no_profile(std::env::var("XDG_STATE_HOME").ok().as_deref(), home.as_deref()).map_err(no_folder)?;
    let words = pane_words(
        (id, pane),
        &read,
        yes,
        home.as_deref(),
        &managed,
        &crate::panel::request::claude_path(),
        &none,
    )?;
    let why = format!(
        "cockpit: not resumed, its folder is gone: {}. Make it again, then resume",
        crate::store::home_path(folder)
    );
    Ok(in_folder(folder, &why, &words))
}

/// #1746: the words that resume session `id` off `read`, `pane`'s [`ACCOUNT`]: under the account
/// its hooks recorded for the session, [`data::session_cfg`] (#2003), by [`account`] and
/// [`run_as`], with `claude` the program, `managed` the managed settings' folder and `none` the
/// empty profile folder ([`words_under`]). `Err` when a field is missing, when the pane no longer
/// holds `id`, when [`data::ran_apart`] asks first and `yes` is not given (#3043), when its hooks
/// marked the dir unseen, or as [`account`] and [`run_as`] refuse.
fn pane_words(
    (id, pane): (&str, &str),
    read: &str,
    yes: bool,
    home: Option<&str>,
    managed: &std::path::Path,
    claude: &str,
    none: &std::path::Path,
) -> Result<String, Refused> {
    let f: Vec<&str> = read.splitn(4, SEP).collect();
    let [session, unseen, trace, cfg] = f[..] else {
        return Err(Refused::new("tmux gave no whole answer for the pane's account", NO_ANSWER));
    };
    if session != id {
        return Err(Refused::new(
            format!("the pane no longer holds session {id}"),
            format!("not resumed, {pane} has another conversation now. Look, then press o again"),
        ));
    }
    if let Some(why) = data::ran_apart(trace).filter(|_| !yes) {
        return Err(Refused::new(
            format!("{why}. The resume would start it outside one: pass --yes=sandbox to resume it anyway"),
            format!("{pane} would lose something. Press the key again to see what, then decide"),
        ));
    }
    account(data::session_cfg(session, unseen, cfg), home, managed, "not resumed")?;
    // main has checked the id
    words_under(id, cfg, &Ok(Vec::new()), claude, none)
        .and_then(|w| w.ok_or_else(|| format!("{id:?} is no session id")))
        .map_err(|why| no_claude(why, "not resumed"))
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
/// `accounts start` runs claude, with Anthropic profiles read from the empty folder `none`
/// ([`no_profile`](data::accounts::no_profile), #2612): [`words_under`], then [`in_folder`],
/// with no message. `None` for an id that is no session id. `Err` for a claude program `env` cannot
/// run, and for `flags` that
/// could not be kept, never a line without them. A layout restore's ([`crate::layout`]) and
/// `resume restart`'s ([`restart`]).
pub(crate) fn resume_line(
    id: &str,
    config: &str,
    flags: &Result<Vec<String>, String>,
    folder: &str,
    claude: &str,
    none: &std::path::Path,
) -> Result<Option<String>, String> {
    let Some(words) = words_under(id, config, flags, claude, none)? else {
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
    Refused(Refused),
    /// the old claude is ended and the new one ended before it showed: the session did not resume
    Ended(Refused),
    Unsure(Refused),
}

impl<T: Into<Refused>> From<T> for Unrestarted {
    fn from(no: T) -> Self {
        Unrestarted::Refused(no.into())
    }
}

/// #2671: `cockpit-tui resume restart %N`, after `--seen <pid>/<session-id>/<claude>` if given
/// ([`pressed_claude`]), with a plain `--yes`, or any of `--yes=text`, `--yes=background` and
/// `--yes=dropped`: exit 0 restarted, 1 refused with nothing
/// written, 3 did not resume (the old claude ended, and the new one ended before it showed), 4 not
/// known, or resumed and not billed as before (#2868). A restart says one line on stderr and the rest two
/// ([`Refused::tell`]),
/// whose failed write changes no exit ([`out::err_line`](crate::out::err_line)), so a terminal closed
/// during the restart leaves the exit true. Nothing goes to stdout.
fn restart_main(pane: &str, seen: Option<&str>, yes: data::Yes) -> i32 {
    match restart(pane, seen, yes) {
        Ok(said) => {
            crate::out::err_line(said);
            0
        }
        Err(e) => {
            let (no, exit) = match e {
                Unrestarted::Refused(no) => (no, 1),
                Unrestarted::Ended(no) => (no, 3),
                Unrestarted::Unsure(no) => (no, 4),
            };
            no.tell("resume");
            exit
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
/// job's session, holds no session id, whose subagents cannot be read, whose claude runs in a
/// sandbox ([`data::agents::mark_apart`], #3037), whose claude is not the one
/// its hooks named in `@cockpit_claude_pid` (one started with its hooks off may hold another
/// conversation), whose shell holds another agent too ([`data::alone`], #2975), that the one idle rule holds, that the
/// account mod bills to an account it could not bill again ([`bill_again`](crate::fleet::bill_again), #2868), and whose session [`resuming`] can't resume, in that order. Then, after
/// all that no yes moves, one that may lose what `yes` does not cover
/// ([`hand_yes`](crate::fleet::hand_yes)), in one refusal: a background command, unsent or queued
/// text, and what its resume would go without that changes its session, a flag, bypassPermissions
/// or a login, provider or base URL variable named by its name
/// ([`Resumed::changes`](crate::layout::Resumed)). Every other variable it goes without is named
/// in its line alone. Right before the write it reads the pane again ([`data::unchanged`]), that
/// it runs the claude `seen` names, or with none the claude its first read saw, that this claude
/// is in front and the one the hooks named (#2969), its account too.
///
/// The write is one tmux call: `remain-on-exit failed`, so a resume that claude ends in an error
/// keeps its pane and its words, then [`respawn_args`], whose line prints one empty line before
/// claude starts, so the line tmux draws on a dead pane pushes only that one off, then the end of the old
/// claude's state ([`ended_call`](crate::panestate::ended_call)), then the unset of its account mod marks ([`MOD_RECORD`](data::MOD_RECORD)), then
/// [`RESTARTED`](data::RESTARTED) set to the new process's `#{pane_pid}`, which the new claude's
/// start note reads (#2671), all behind the switch's draft gate unless the person said yes to
/// unsent or queued text ([`gated_launch`](crate::fleet::gated_launch)). It then waits up to
/// [`START_WAIT`](crate::layout::restore::START_WAIT) for the pane's new claude, which its
/// SessionStart names in `@cockpit_claude_pid` (hook/session.rs): set, and not the claude the pane
/// ran. `@cockpit_session` is no sign, as the resume keeps it. Then it unsets `remain-on-exit`, so
/// a later exit of that claude closes the pane as before. A pane that died first failed, and says
/// claude's exit status or signal, and one that closed did not resume ([`awaited`]). A pane the account
/// mod billed is then billed to the same account again ([`billed_again`]). `Ok` says what
/// was done, and what the resume left out.
fn restart(pane: &str, seen: Option<&str>, yes: data::Yes) -> Result<String, Unrestarted> {
    use data::{Asker, Seen, Verdict};
    let act = data::Act::Restart;
    let found = data::accounts::read().map_err(|why| Refused::accounts_unread(act, why))?;
    // an ended claude's pane is no agent's: restart_read gives none for it (row_pane)
    let read = data::claude_of_read(pane, act, data::restart_read(pane, &found.accounts), |r| &r.pane)?;
    let p = &read.pane;
    if !p.job.is_empty() {
        return Err(crate::fleet::busy_line(pane, data::Busy::Job, "restart").into());
    }
    let id = p.sess.clone();
    if !crate::board::is_session_id(&id) {
        return Err(Refused::new(
            format!("{pane} holds no session id, so there is nothing to resume"),
            format!("{pane} has no conversation yet. Send it a prompt first"),
        )
        .into());
    }
    // #1984: nothing in this process reads subagents before restart_read, so the reason is its
    // read's
    if let Some(why) = data::subagents::take_unread() {
        let why = format!("{pane} was not restarted, as cockpit cannot tell whether its background subagents still run: {why}");
        return Err(Refused::maybe_busy(pane, why).into());
    }
    let refused = |why: &str| format!("{pane} was not restarted: {why}");
    let told = |no: Refused| no.because(refused);
    if data::agents::mark_apart(&p.claude, &p.pid) {
        return Err(crate::fleet::apart(pane, refused(data::agents::APART)).into());
    }
    // the session the pane's hooks recorded is its claude's only while that claude is the one they
    // named: a claude started with its hooks off writes neither, and a restart would
    // end it to resume another conversation
    data::named_front(&p.claude).map_err(|no| told(no.refused(act, pane)))?;
    data::alone(pane, act, &p.pid).map_err(told)?;
    let by = Asker::Person { yes };
    let doubt = match p.busy(by) {
        Verdict::Busy(busy) => return Err(crate::fleet::busy_line(pane, busy, "restart").into()),
        Verdict::Ask(doubt) => Some(doubt),
        Verdict::Free => None,
    };
    // #2868: the new claude's SessionStart drops the bill, so it is written again after it, and a pane
    // whose bill could not be is left as it is
    let bill = match read.bill.as_str() {
        "" => None,
        to => Some((to, crate::fleet::bill_again(to, &found.accounts).map_err(told)?)),
    };
    let config = read.layout.as_ref().and_then(|l| l.cfg.as_deref());
    let resuming = resuming(pane, &read, config).map_err(told)?;
    // #2673: a yes to each thing the restart may lose, the switch's own rule, and to what changes
    // the session that the resume drops, all in one refusal, after every refusal no yes moves, so
    // a person who says yes is not refused for another reason after all
    let state_seen = crate::fleet::hand_yes(pane, by, doubt, None, &resuming.changes)?;
    // the board's claude at the key press, else this restart's own read
    let pressed = match seen {
        Some(id) => id.to_string(),
        None => data::claude_id(p),
    };
    data::unchanged(
        pane,
        act,
        &[
            Seen::Claude(pressed),
            Seen::Idle { by, free: doubt.is_none() },
            Seen::Account(read.on.clone()),
            Seen::Alone,
        ],
    )?;
    let args = resuming.args(pane);
    let login = read.login.as_deref().unwrap_or("account");
    // the respawn's call unsets the bill, so an end that does not reach billed_again says so
    let unsure = |no: Refused| {
        Unrestarted::Unsure(match &bill {
            None => no,
            Some((to, _)) => no.because(|why| {
                format!("{why}. A claude this restart started runs on its login {login} and is no longer billed to {to}: m switches it")
            }),
        })
    };
    crate::fleet::gated_launch(pane, by, args, state_seen.as_deref(), "", "restart").map_err(|e| match e.exit() {
        4 => unsure(Refused::new(e.to_string(), slow(pane))),
        _ => Unrestarted::Refused(e.refused("not restarted")),
    })?;
    // from here to the last write nothing is printed: a failed print would end the run
    let shown = awaited(p, &id).map_err(|e| match e {
        Unrestarted::Unsure(why) => unsure(why),
        e => e,
    })?;
    let billed = match &bill {
        None => String::new(),
        Some((to, file)) => billed_again(pane, to, file, &shown.claude, login)
            .map_err(|no| Unrestarted::Unsure(no.because(|why| format!("{pane} resumed {}, but {why}", short(&id)))))?,
    };
    if let Some(why) = shown.stays {
        return Err(Unrestarted::Unsure(Refused::new(
            format!("{pane} resumed {}{billed}, but {why}", short(&id)),
            stays_open(p),
        )));
    }
    Ok(format!("cockpit: {pane} restarted{billed} and {}", resuming.did()))
}

/// #2868: how long R of a billed pane waits for the new claude's account mod, once that claude
/// showed. The mod writes its draft mark as its session starts, so the wait is most often over at the first
/// look. A mod that does not load never writes one.
const MOD_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// #2868: bills `pane` to `to` again, its token file `file`, once the account mod shows in `claude`, the
/// one a restart started there: its draft mark ([`DRAFT`](data::DRAFT)) names it. A claude with no mod
/// would show `to` while its requests go out on `login`. Up to [`MOD_WAIT`]. It prints
/// nothing: [`out::line`](crate::out::line) ends the process when its terminal is gone, and the pane
/// would stay on its login. `Ok` is what the
/// restart's line says of the bill, a switch that billed the pane meanwhile included, and `Err` why
/// the pane is not billed to `to`, or that it is not known.
fn billed_again(pane: &str, to: &str, file: &str, claude: &str, login: &str) -> Result<String, Refused> {
    use crate::layout::restore::START_POLL;
    let gone = || Refused::new(format!("its claude ended before it was billed to {to} again"), closed_again(pane));
    let on_login = || format!("{pane} is back, but on account {login}. Press m to change it");
    let unknown = || format!("{pane} is back, but maybe on another account. Look, then press m to change it");
    let end = std::time::Instant::now() + MOD_WAIT;
    loop {
        let look = crate::layout::pane_read("restart mod wait", pane, &format!("#{{{}}}", data::DRAFT));
        match &look {
            Ok(Some(mark)) if mark.split_once(' ').is_some_and(|(_, c)| c == claude) => break,
            Ok(None) => return Err(gone()),
            // no mark yet, or cut or not answered: read again
            _ => {}
        }
        if std::time::Instant::now() >= end {
            let secs = MOD_WAIT.as_secs();
            return Err(match look {
                Ok(_) => Refused::new(
                    format!("it runs on its login {login}, not on {to}: its claude showed no account mod in {secs} s. m switches it"),
                    on_login(),
                ),
                Err(why) => Refused::new(
                    format!(
                        "which account it runs on is not known, and it was not billed to {to} again: whether its account mod loaded could not be read in {secs} s: {why}"
                    ),
                    unknown(),
                ),
            });
        }
        std::thread::sleep(START_POLL);
    }
    let billed = crate::fleet::write_bill(pane, to, file, Some(claude)).map_err(|e| {
        // the pane may have closed since the mod showed
        match crate::layout::pane_read("bill pane read", pane, "#{pane_id}") {
            Ok(None) => gone(),
            _ => Refused::new(e.to_string(), unknown()),
        }
    })?;
    if billed {
        return Ok(format!(", billed to {to} again"));
    }
    match crate::layout::pane_read("bill read", pane, data::clean_option!("@cockpit_bill")) {
        Ok(Some(now)) if !now.is_empty() => Ok(format!(", billed to {now} by a switch since")),
        Ok(Some(_)) => Err(Refused::new(
            format!("it runs on its login {login}, not on {to}: another claude is there now. m switches it"),
            on_login(),
        )),
        Ok(None) => Err(gone()),
        Err(why) => Err(Refused::new(
            format!("which account it is billed to is not known: {why}"),
            unknown(),
        )),
    }
}

/// What a restart says of `pane` when whether its claude came back is not known.
fn slow(pane: &str) -> String {
    format!("{pane} is slow to come back. Go to it: an error there means it didn't")
}

/// What it says of a pane that closed.
fn closed_again(pane: &str) -> String {
    format!("{pane} closed and didn't come back. Run claude --resume to get it back")
}

/// What it says of a pane that tmux may keep open after its claude ends.
fn stays_open(p: &data::Pane) -> String {
    let (who, at, close) = (p.called(), crate::pick::clean(&p.wher), crate::board::close_there());
    format!("{who} is back, but its pane in window {at} may stay open when Claude ends.{close}")
}

/// A session [`resuming`] found it can resume in its own pane, and what the resume leaves out.
pub(crate) struct Resuming {
    id: String,
    /// the file the resume reads and adds to
    transcript: std::path::PathBuf,
    folder: String,
    /// what the pane runs ([`resume_line`])
    line: String,
    /// as [`Resumed`](crate::layout::Resumed) has them
    left_out: Vec<String>,
    pub(crate) changes: Vec<String>,
}

/// The session `read` saw in `pane`, resumed there under the account whose recorded config dir is
/// `config`, or why it can't be: its row or its flags cannot be read, it runs in another pane too,
/// or the account ([`account`]), the start folder
/// ([`folder_reason`](crate::layout::restore::folder_reason)), the transcript or the flags
/// ([`check_flags`](crate::layout::restore::check_flags)) refuse. It writes nothing.
fn resuming(pane: &str, read: &data::Restarting, config: Option<&str>) -> Result<Resuming, Refused> {
    use crate::layout::restore;
    let id = &read.pane.sess;
    let layout = read
        .layout
        .as_ref()
        .ok_or_else(|| Refused::start_unknown(data::Act::Restart, pane, "tmux's row of it is not one a layout save reads"))?;
    let resumed = crate::layout::resume_flags(layout)?;
    if let Some(other) = elsewhere(&panes().map_err(|why| Refused::no_answer(data::Act::Restart, why))?, id, pane) {
        return Err(Refused::new(
            format!("its session {} runs in {other} too", short(id)),
            format!("not restarted, {pane} has the same conversation open twice. Close one"),
        ));
    }
    let home = std::env::var("HOME").ok();
    let dir = account(config, home.as_deref(), &data::accounts::managed_root(), "not restarted")?;
    let folder = layout.resume_dir.clone().ok_or_else(|| {
        Refused::new(
            "its hooks recorded no start folder for its session",
            "not restarted, its folder isn't known. Go to it, then run claude --resume",
        )
    })?;
    if let Some(why) = restore::folder_reason(&folder, false) {
        return Err(no_start(why, &folder, "not restarted", "restart it"));
    }
    let transcript = restore::resumable(&dir, id, &folder, pane)?;
    let flags = Ok(resumed.args);
    restore::check_flags(&flags, pane)?;
    let state = std::env::var("XDG_STATE_HOME").ok();
    let none = data::accounts::no_profile(state.as_deref(), home.as_deref()).map_err(no_folder)?;
    let claude = crate::panel::request::claude_path();
    let line = resume_line(id, config.unwrap_or_default(), &flags, &folder, &claude, &none)
        .and_then(|line| line.ok_or_else(|| format!("{id:?} is no session id")))
        .map_err(|why| no_claude(why, "not restarted"))?;
    Ok(Resuming {
        id: id.clone(),
        transcript,
        folder,
        line,
        left_out: resumed.left_out,
        changes: resumed.changes,
    })
}

impl Resuming {
    /// The one tmux call that restarts `pane` and resumes the session, as [`restart`] says. It ends the old claude's
    /// state, as the new one may have no hooks to. The session's id and the claude's mark stay, so a sweep finds a
    /// resume that failed. The switch adds the account it moves to.
    pub(crate) fn args(&self, pane: &str) -> Vec<String> {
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
        args.extend(respawn_args(pane, &self.folder, &format!("echo; {}", self.line)));
        args.push(";".into());
        args.extend(crate::panestate::ended_call(pane));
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
        args
    }

    /// [`awaited`] for the switch (#2902), `p` the pane as read before the
    /// restart: `Err` in words that say themselves what became of the pane.
    pub(crate) fn shown(&self, p: &data::Pane) -> Result<(), Refused> {
        let shown = awaited(p, &self.id).map_err(|e| match e {
            Unrestarted::Refused(no) | Unrestarted::Ended(no) | Unrestarted::Unsure(no) => no,
        })?;
        shown.stays.map_or(Ok(()), |why| {
            Err(Refused::new(
                format!("{} resumed {}, but {why}", p.id, short(&self.id)),
                stays_open(p),
            ))
        })
    }

    /// What the restart did, for the switch's line.
    pub(crate) fn did(&self) -> String {
        let left = if self.left_out.is_empty() {
            String::new()
        } else {
            format!(", without {}", self.left_out.join(", "))
        };
        format!("resumed session {}{left}", short(&self.id))
    }
}

/// #2902: why a conversation does not go on under account `next`: its folder has none, or a copy.
fn own_folder(next: &str) -> String {
    format!("{next} keeps its conversations in a folder of its own")
}

/// #2902: what a restart of a pane under another account does to its conversation.
pub(crate) enum Conversation {
    /// it has none yet, so a new session loses nothing
    None,
    /// the restart resumes it, from the file that the pane's own account reads
    Resumes(Box<Resuming>),
    /// a new session would start without it, or cockpit cannot tell, and why
    Lost(String),
}

/// #2902: [`Conversation`] of `read`'s claude in `pane` when it restarts under account `next`,
/// whose recorded config dir is `config`, `""` for Claude Code's default. `None` only when the pane
/// had no turn its hooks saw and its own account's folder, read whole, holds no transcript of its
/// session. [`Resumes`](Conversation::Resumes) when [`resuming`] can resume it there from the file its
/// own account reads ([`one_file`](data::transcript::one_file)), so a switch back resumes it too. Anything else is
/// [`Lost`](Conversation::Lost).
pub(crate) fn conversation_under(pane: &str, read: &data::Restarting, next: &str, config: &str) -> Conversation {
    let (id, layout) = (&read.pane.sess, read.layout.as_ref());
    if !crate::board::is_session_id(id) {
        return Conversation::Lost("cockpit knows no session of it, so it cannot tell whether it has a conversation".into());
    }
    let home = std::env::var("HOME").ok();
    let Some(own) = layout
        .and_then(|l| l.cfg.as_deref())
        .and_then(|c| data::account_dir(c, home.as_deref()))
    else {
        return Conversation::Lost("its hooks recorded no account folder, so cockpit cannot tell whether it has a conversation".into());
    };
    match data::transcript::never_written(&own, id) {
        Ok(true) if read.pane.doubt() == Some(data::Doubt::NoState) => return Conversation::None,
        Ok(true) => return Conversation::Lost(format!("its own account's folder holds no transcript of {}", short(id))),
        Ok(false) => {}
        Err(e) => {
            return Conversation::Lost(format!(
                "its account's folder cannot be read, so cockpit cannot tell whether it has a conversation: {e}"
            ));
        }
    }
    // the usual case first, so its reason is the one a person reads
    let theirs = data::account_dir(config, home.as_deref());
    if theirs.is_some_and(|d| data::transcript::never_written(&d, id).is_ok_and(|none| none)) {
        return Conversation::Lost(own_folder(next));
    }
    let resumes = resuming(pane, read, Some(config)).and_then(|r| Ok((crate::layout::restore::resumable(&own, id, &r.folder, pane)?, r)));
    match resumes.map(|(mine, r)| (data::transcript::one_file(&mine, &r.transcript), r)) {
        Ok((Ok(true), r)) => Conversation::Resumes(Box::new(r)),
        Ok((Ok(false), _)) => Conversation::Lost(own_folder(next)),
        Ok((Err(e), _)) => Conversation::Lost(format!("the conversation's file under {next} cannot be read: {e}")),
        Err(why) => Conversation::Lost(format!("it does not go on under {next}: {why}")),
    }
}

/// The claude [`awaited`] saw start in a pane.
struct Shown {
    /// its `@cockpit_claude_pid`
    claude: String,
    /// why the pane may stay open after it, when tmux did not unset `remain-on-exit`
    stays: Option<String>,
}

/// #2671: [`restart`]'s wait for the new claude after the respawn, `p` the pane as it was
/// read before: every [`START_POLL`](crate::layout::restore::START_POLL)
/// for up to [`START_WAIT`](crate::layout::restore::START_WAIT), one read of whether the pane is
/// dead, its exit status or signal and the mark ([`pane_read`](crate::layout::pane_read)). A pane
/// that is gone ends the wait: `remain-on-exit failed` closes it when claude exits 0, so the
/// session did not resume there. A dead pane is a resume that failed: it stays, with claude's
/// words. A mark set and not `claude` is the new claude, and `remain-on-exit` is unset: an unset
/// tmux did not answer in 2 s is said as not known, as it may still land (#2695), and either way the
/// claude is handed back ([`Shown`]). An unset mark, or the old one, is no start yet: the old one
/// stays until the new claude's SessionStart writes its own, as the old claude's SessionEnd is
/// refused after the respawn (#3070). A read tmux cut or did not answer is read again.
fn awaited(p: &data::Pane, id: &str) -> Result<Shown, Unrestarted> {
    let (pane, claude, at) = (p.id.as_str(), p.claude.as_str(), crate::pick::clean(&p.wher));
    use crate::layout::restore::{START_POLL, START_WAIT};
    let reads = START_WAIT.as_millis() / START_POLL.as_millis();
    for _ in 0..reads {
        std::thread::sleep(START_POLL);
        let field = "#{pane_dead}\u{1f}#{pane_dead_status}\u{1f}#{pane_dead_signal}\u{1f}#{@cockpit_claude_pid}";
        let read = match crate::layout::pane_read("restart wait", pane, field) {
            Ok(Some(read)) => read,
            Ok(None) => {
                return Err(Unrestarted::Ended(Refused::new(
                    format!(
                        "{pane} closed before its new claude showed, so session {} did not resume in it: a claude that exits with status 0 closes its pane",
                        short(id)
                    ),
                    closed_again(pane),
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
            let close = crate::board::close_there();
            return Err(Unrestarted::Ended(Refused::new(
                format!(
                    "{pane} did not resume {}: claude {ended}. The pane stays open in window {at} with claude's words.{close}",
                    short(id)
                ),
                format!("{} didn't come back. See why in window {at}.{close}", p.called()),
            )));
        }
        if !now.is_empty() && now != claude {
            let unset = data::tmux_write_said(&["set-option", "-pu", "-t", pane, "remain-on-exit"]);
            return Ok(Shown {
                claude: now.to_string(),
                stays: unset.err().map(|e| {
                    e.named_as(
                        "whether tmux unset its remain-on-exit is not known, so a later exit of its claude may leave the pane open",
                        |e| format!("tmux did not unset its remain-on-exit, so a later exit of its claude leaves the pane open: {e}"),
                    )
                }),
            });
        }
    }
    let secs = START_WAIT.as_secs();
    // no full stop at the end, as [`restart`] may go on after it
    let close = Some(crate::board::close_there())
        .filter(|c| !c.is_empty())
        .map_or_else(String::new, |c| format!(".{c}"));
    Err(Unrestarted::Unsure(Refused::new(
        format!(
            "{pane} showed no new claude in {secs} s, so whether it resumed {} is not known. Look at the pane: claude's own screen means it resumed. An error there means it did not, and the pane stays open in window {at} with it{close}",
            short(id)
        ),
        slow(pane),
    )))
}

/// #2671: whether `s`, `resume restart`'s `--seen`, is a claude as [`claude_id`](data::claude_id)
/// names one: the pane's process id, `/`, a session id, `/`, and the claude's process, or
/// nothing where no hook named one, which the restart then says ([`data::named_front`]).
fn pressed_claude(s: &str) -> bool {
    let f: Vec<&str> = s.split('/').collect();
    matches!(f[..], [pid, id, claude]
        if !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())
            && crate::board::is_session_id(id)
            && (claude.is_empty() || data::agents::split_key(claude).is_some()))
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
/// The pane keeps its id. The same call then marks the new process on the pane
/// ([`STARTED`](data::STARTED), #3070), so a late hook of the claude it ended writes nothing there:
/// twice with -q, as [`data::twice_q`] does, and a cut value is empty, which matches no process.
pub(crate) fn respawn_args(pane: &str, folder: &str, line: &str) -> Vec<String> {
    let at = crate::branch::fesc(folder);
    let mark = [";", "set-option", "-pqF", "-t", pane, data::STARTED, "#{pane_pid}"];
    let mut args = vec!["respawn-pane", "-k", "-t", pane, "-c", at.as_str(), line];
    args.extend(mark);
    args.extend(mark);
    args.into_iter().map(String::from).collect()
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
    let message = if message.is_empty() {
        String::new()
    } else {
        crate::pick::shown_error(message)
    };
    format!("exec /bin/sh -c {} sh {} {} {words}", q(GUARD), q(folder), q(&message))
}

/// [`in_folder`]'s guard: `$1` the folder, `$2` the message, then the program and its words.
const GUARD: &str = r#"cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@""#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::accounts::STRIPPED;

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
}
