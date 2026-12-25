//! `cockpit-tui layout plan|restore <save>` (#1691): what a restore of a save would do on the
//! live server, per window and per pane, adding only what is missing, and the restore that does
//! it. docs/layouts.md, "Layout saves".
use crate::branch::{FolderFault, folder_fault};
use crate::data::accounts::MAIN;
use crate::data::{LayoutPane, Reread, Unlisted, WriteError, cut_words};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What a restore does with one saved window.
#[derive(Debug, PartialEq)]
pub(super) struct WindowPlan {
    pub session: String,
    pub saved_index: u32,
    pub name: String,
    pub auto_name: bool,
    pub layout: String,
    pub fate: WindowFate,
    pub panes: Vec<PanePlan>,
    /// What a restore's steps say of the window beyond its panes: a layout tmux refused, a
    /// window left at another index, a role not set.
    pub notes: Vec<String>,
}

/// What a restore does with one saved pane.
#[derive(Debug, PartialEq)]
pub(super) struct PanePlan {
    pub saved_index: u32,
    /// The folder the pane was in, `None` when the save has none; where it starts is its fate's
    /// `folder`.
    pub cwd: Option<String>,
    pub role: String,
    pub run: Run,
    pub fate: PaneFate,
    /// True once [`pane_fate`] chose your home folder for it, no folder being saved (#2689).
    pub home: bool,
}

/// What the pane ran, as the save keeps it: `None` where the save has `null`.
#[derive(Debug, PartialEq)]
pub(super) enum Run {
    Shell,
    /// `dir` is the folder its session started in, as the save holds it. `dir_read` is true once
    /// [`pane_fate`] has read that folder from the session's transcript, the save having none
    /// (#2406). `flags` is the save's `args`, the flags to pass again, or its `args_fault`, why
    /// they cannot be. `left_out` notes what `args` leave out of its launch
    /// ([`super::pass_again`]).
    Claude {
        id: Option<String>,
        config: Option<String>,
        dir: Option<String>,
        dir_read: bool,
        flags: Result<Vec<String>, String>,
        left_out: Vec<String>,
    },
    Ssh(Option<Vec<String>>),
}

/// The fate of a saved pane. One that is made holds the `folder` it starts in, which
/// [`pane_fate`] chose.
#[derive(Debug, PartialEq)]
pub(super) enum PaneFate {
    /// Made, running what it ran; `role_held_by` is the live pane that holds its role already.
    Restore { role_held_by: Option<String>, folder: String },
    /// Its conversation runs in the pane `at` already, or in one this restore starts first: made
    /// as a shell.
    Running { at: String, folder: String },
    /// Not made, for this reason.
    Fail(String),
    /// In a window that is there; `missing` is the session id (8 chars) of its Claude Code that
    /// the live window does not hold.
    There { missing: Option<String> },
    /// In a window that is there, its Claude Code, session id `id` (8 chars), run by the claude
    /// of live pane `at`, by its argv: its pane holds no session id yet ([`unmarked`], #2859).
    Resumed { id: String, at: String },
}

/// Every saved window and pane, and what a restore does with each.
#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    /// The save's file name, as `layout list` names it.
    pub save: String,
    pub windows: Vec<WindowPlan>,
}

/// The plan of save `save` (a name from `layout list`, or `latest`) against the live server
/// ([`plan_on`]).
pub(super) fn plan(w: &dyn super::World, save: &str) -> Result<Plan, String> {
    let up = w.server_up()?;
    let dir = saves_dir(w, save)?;
    let _held = super::lock(&dir, libc::LOCK_SH)?;
    plan_on(w, up, &dir, save)
}

/// The plan, with the folder's lock held by the caller, against what the server has: `up` is
/// [`super::World::server_up`]'s answer. A server `exit-empty off` keeps up with no session has
/// no pane and runs nothing, so the plan is against none (#1893): tmux refuses its live read,
/// `list-panes -a`, with "no current target". `layout plan` and a restore both plan so (#1957).
fn plan_on(w: &dyn super::World, up: bool, dir: &Path, save: &str) -> Result<Plan, String> {
    if up {
        plan_under(w, dir, save)
    } else {
        plan_under(&super::Serverless(w), dir, save)
    }
}

/// The saves folder, when there is one.
fn saves_dir(w: &dyn super::World, save: &str) -> Result<PathBuf, String> {
    let dir = super::dir(w)?;
    if !crate::store::present_dir(&dir, crate::store::euid())? {
        return Err(missing(save));
    }
    Ok(dir)
}

fn missing(save: &str) -> String {
    if save == "latest" {
        "no save yet".into()
    } else {
        format!("no save {}", flag_word(save))
    }
}

/// The plan, with the folder's lock held by the caller.
fn plan_under(w: &dyn super::World, dir: &Path, save: &str) -> Result<Plan, String> {
    let (name, v) = read_named(dir, save)?;
    let (live, left_out) = w.panes().map_err(|e| match e {
        Unlisted::Cut => format!("the live read: {}", cut_words("pane listing")),
        Unlisted::Failed(why) => why,
    })?;
    if left_out > 0 {
        let rows = super::left_out_rows(left_out);
        return Err(format!("the live read {rows}: what is there cannot be told"));
    }
    let mut windows = windows(&v, &live)?;
    let home = w.var("HOME");
    let managed = w.managed();
    // the conversations this restore starts, and the pane each starts in
    let mut started: Vec<(String, String)> = Vec::new();
    for win in &mut windows {
        match win.fate {
            WindowFate::There { index } => there_fates(win, index, &live),
            WindowFate::Split { ref at } => {
                let why = split(at);
                for p in &mut win.panes {
                    p.fate = PaneFate::Fail(why.clone());
                }
            }
            WindowFate::Add { .. } => {
                for p in &mut win.panes {
                    let target = place(&win.session, win.saved_index, p.saved_index);
                    p.fate = pane_fate(w, p, home.as_deref(), &managed, &live, &mut started, target)?;
                }
            }
        }
    }
    Ok(Plan { save: name, windows })
}

/// Why a window whose Claudes run in the live windows `at` of its session is not made: which
/// of them it is cannot be told (#2453).
fn split(at: &[u32]) -> String {
    let at: Vec<String> = at.iter().map(u32::to_string).collect();
    let list = match at.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => at.concat(),
    };
    format!("its claudes run in windows {list} of the session, so which one it is cannot be told")
}

/// The panes of `win`, a window that is there at `index`: one whose Claude Code a live pane of it
/// runs by its argv alone is [`PaneFate::Resumed`] ([`unmarked`], #2859), and one whose Claude
/// Code no live pane of it runs is `missing`.
fn there_fates(win: &mut WindowPlan, index: u32, live: &[LayoutPane]) {
    let panes: Vec<&LayoutPane> = live.iter().filter(|p| p.session == win.session && p.window == index).collect();
    // the sessions the window's claudes run (`LayoutPane::claude_session`, #2048)
    let held: Vec<&str> = panes.iter().filter_map(|p| p.claude_session.as_deref()).collect();
    for p in &mut win.panes {
        if let Run::Claude { id: Some(id), .. } = &p.run
            && !held.contains(&id.as_str())
        {
            p.fate = match panes.iter().find(|l| unmarked(l) == Some(id.as_str())) {
                Some(l) => PaneFate::Resumed {
                    id: short(id).to_string(),
                    at: l.id.clone(),
                },
                None => PaneFate::There {
                    missing: Some(short(id).to_string()),
                },
            };
        }
    }
}

/// #2859: the conversation live pane `p` runs, for a restore's match: its session id
/// ([`LayoutPane::claude_session`]), else the one its argv resumes ([`unmarked`]).
fn conversation(p: &LayoutPane) -> Option<&str> {
    p.claude_session.as_deref().or_else(|| unmarked(p))
}

/// #2859: the conversation the claude of live pane `p` resumes by its argv, `--resume <id>` or
/// `--resume=<id>` (`super::pass_again`), while the pane holds no session id: a claude this or an
/// earlier restore started, whose SessionStart hook has not marked its pane yet, so a second
/// restore does not resume its conversation again. Once the pane holds a session id the argv is
/// not read: after a `/clear` it still names the conversation before. The limit: a claude whose
/// hooks are off and that was moved to another conversation still counts as the one its argv
/// names. A pane still in `sh` or `env` before the exec runs no claude yet, so the argv rule does
/// not cover it.
fn unmarked(p: &LayoutPane) -> Option<&str> {
    let (crate::data::Runs::Claude(Some(argv)), None) = (&p.runs, &p.claude_session) else {
        return None;
    };
    super::pass_again(argv.split_first()?.1).ok()?.resumes
}

/// Save `save` from `dir`: `latest`, the newest, or a name the folder holds. A name is matched
/// against the folder's saves, so no path reaches a read.
fn read_named(dir: &Path, save: &str) -> Result<(String, Value), String> {
    let names = super::saves(dir)?;
    let name = if save == "latest" {
        names.last()
    } else {
        names.iter().find(|n| *n == save)
    };
    let name = name.ok_or_else(|| missing(save))?;
    let v = super::read_save(&dir.join(name)).map_err(|why| format!("save {name} cannot be read: {why}"))?;
    Ok((name.clone(), v))
}

/// The fate of a pane of a window the restore adds: the first check that fails names why it is
/// not made. Whether its conversation runs already comes first and needs only its id, so a pane
/// is checked for what its own fate uses: a shell standing in needs no start folder, account,
/// transcript or flags. The one place that chooses the folder a made pane starts in: a
/// conversation resumes in the folder its session started in, where `claude --resume` finds
/// it, and a shell, one standing in for a conversation that runs already included, and ssh
/// start where the pane was. A conversation to resume whose save has no start folder takes the
/// one its transcript names ([`crate::data::transcript::first_cwd`]), under its account (#2406),
/// and `p` is marked so. A shell or ssh pane with no folder saved, a stand-in included, starts
/// in your home folder, `HOME` as [`crate::data::accounts::home_from`] takes it, and `p` is
/// marked so (#2689): a made pane's folder is always named, so tmux never picks one. No other
/// fallback: a folder tmux could not enter ([`folder_fault`], #1796), or an account, a
/// transcript, a flag to pass again ([`check_flags`]) or an ssh command that is not there, fails
/// the pane. When whether its conversation runs cannot be told, the plan is refused, and the
/// line names the pane and its claude before the reason (#2718).
fn pane_fate(
    w: &dyn super::World,
    p: &mut PanePlan,
    home: Option<&str>,
    managed: &Path,
    live: &[LayoutPane],
    started: &mut Vec<(String, String)>,
    target: String,
) -> Result<PaneFate, String> {
    let fail = |why: String| Ok(PaneFate::Fail(why));
    let role_held_by = live
        .iter()
        .find(|l| !p.role.is_empty() && l.role == p.role)
        .map(|l| place(&l.session, l.window, l.pane));
    let mut running = None;
    if let Run::Claude { id, .. } = &p.run {
        let Some(id) = id.as_deref().filter(|id| crate::board::is_session_id(id)) else {
            return fail("no session id saved".into());
        };
        let first = || started.iter().find(|(s, _)| s == id).map(|(_, at)| at.clone());
        running = w
            .running(id)
            .map_err(|e| format!("{target}, claude {}: whether it runs cannot be told: {e}", short(id)))?
            .or_else(first)
            .or_else(|| live.iter().find(|l| unmarked(l) == Some(id)).map(|l| l.id.clone()));
    }
    let folder = match (&running, &mut p.run) {
        (
            None,
            Run::Claude {
                id: Some(id),
                config,
                dir,
                dir_read,
                ..
            },
        ) => match dir {
            Some(dir) => dir.clone(),
            None => {
                let read = crate::resume::account(config.as_deref(), home, managed).and_then(|cfg| {
                    crate::data::transcript::first_cwd(&cfg, id).map_err(|why| format!("no start folder for {}: {why}", short(id)))
                });
                match read {
                    Ok(read) => {
                        *dir_read = true;
                        read
                    }
                    Err(why) => return fail(why),
                }
            }
        },
        _ => match &p.cwd {
            Some(cwd) => cwd.clone(),
            None => match crate::data::accounts::home_from(home) {
                Ok(h) => {
                    p.home = true;
                    h
                }
                Err(_) => return fail("no folder was saved, and HOME is not set to a full path".into()),
            },
        },
    };
    if let Some(why) = folder_reason(&folder, p.home) {
        return fail(why);
    }
    match (&running, &p.run) {
        (_, Run::Ssh(argv)) if argv.as_ref().is_none_or(Vec::is_empty) => {
            return fail("no ssh command saved".into());
        }
        (
            None,
            Run::Claude {
                id: Some(id),
                config,
                flags,
                ..
            },
        ) => {
            let dir = match crate::resume::account(config.as_deref(), home, managed) {
                Ok(dir) => dir,
                Err(why) => return fail(why),
            };
            if !crate::data::transcript::transcript_in(&dir, id, &folder).is_some_and(|f| f.is_file()) {
                return fail(format!("no transcript of {} for {folder}", short(id)));
            }
            if let Err(why) = check_flags(flags) {
                return fail(why);
            }
            started.push((id.clone(), target));
        }
        _ => {}
    }
    Ok(match running {
        Some(at) => PaneFate::Running { at, folder },
        None => PaneFate::Restore { role_held_by, folder },
    })
}

/// Why a pane fails in `folder`, one tmux could not enter ([`folder_fault`], #1796), or `None`
/// when it could: the plan's reason, and that of a pane that closed before it ran. When `home`,
/// `folder` is your home folder, taken as none was saved for the pane (#2689), and the reason
/// says so: only this failure is one of that folder.
pub(crate) fn folder_reason(folder: &str, home: bool) -> Option<String> {
    let why = match folder_fault(folder)? {
        FolderFault::Gone => format!("folder gone: {folder}"),
        FolderFault::NoEntry => format!("folder can't be entered: {folder}"),
    };
    Some(if home {
        format!("{why}, your home folder: none was saved")
    } else {
        why
    })
}

/// Whether the saved flags of a conversation to resume can be passed again now, or why not, and
/// Claude Code is then not started without them. A save can be edited by hand, so its flags must
/// be just what the save's own parser keeps: an edit then adds no other option, no bypass and no
/// prompt that the parser refuses. The parser drops a word for each note, so that leaves none.
/// Each path must be there, and the settings, of a file or JSON typed as the value, may set no
/// permission mode but `default` or `manual` ([`settings_mode`]) and no `apiKeyHelper`
/// ([`no_helper`], #2606).
pub(crate) fn check_flags(flags: &Result<Vec<String>, String>) -> Result<(), String> {
    let args = flags.as_ref().map_err(String::clone)?;
    let pass = super::pass_again(args)
        .ok()
        .filter(|pass| pass.args == *args)
        .ok_or("its saved flags are not ones a save keeps")?;
    for p in &pass.paths {
        let at = format!("{} {}", p.flag, p.path);
        if let Some(none) = p.missing() {
            return Err(format!("{at}: {none}"));
        }
        if p.flag == "--settings" {
            let read = read_settings(Path::new(p.path));
            read.and_then(|text| settings_mode(&text).and_then(|()| no_helper(&text)))
                .map_err(|why| format!("{at}: {why}"))?;
        }
    }
    // the reason names the flag alone, as the JSON can hold a token (#2008)
    for json in &pass.settings_json {
        settings_mode(json)
            .and_then(|()| no_helper(json))
            .map_err(|why| format!("--settings: {why}"))?;
    }
    Ok(())
}

/// The text of the `--settings` file at `path` ([`read_settings`](crate::data::accounts::read_settings)),
/// or why the mode it sets cannot be told: it cannot be read.
fn read_settings(path: &Path) -> Result<String, String> {
    crate::data::accounts::read_settings(path).map_err(|why| format!("cannot tell which mode it sets: {why}"))
}

/// #2606: `Ok` when `settings`, the text of a `--settings` file or the JSON typed as its value, sets
/// no `apiKeyHelper` ([`sets_api_key_helper`](crate::data::accounts::sets_api_key_helper)), whose
/// key would outrank the account's sign-in. The reason never holds the text, as for the mode.
fn no_helper(settings: &str) -> Result<(), String> {
    if crate::data::accounts::sets_api_key_helper(settings)? {
        return Err("it sets apiKeyHelper, whose key outranks the account's sign-in".into());
    }
    Ok(())
}

/// Whether `settings`, the text of a `--settings` file or the JSON typed as its value, sets no
/// permission mode but `default` or `manual`, or why the pane fails: one test for both (#2008).
/// Claude Code can take the mode it starts in from `permissions.defaultMode`
/// (<https://code.claude.com/docs/en/permission-modes.md>, "Which mode a session starts in"). A
/// session that ended in Manual resumes in the `defaultMode` of a settings file that takes effect
/// (<https://code.claude.com/docs/en/sessions.md>, "Permission mode on resume"). So settings that
/// are passed again could turn the bypass on, or undo a Shift+Tab to Manual (#1691). The docs name
/// `--settings` for the bypass, but not for a session that ended in Manual. JSON that is not an
/// object sets no mode, and text that is no JSON could set any. The reason never holds the text or
/// the mode, as JSON typed as the value can hold a token.
fn settings_mode(settings: &str) -> Result<(), String> {
    let settings: Value = serde_json::from_str(settings).map_err(|e| format!("cannot tell which mode it sets: not JSON: {e}"))?;
    let mode = settings.get("permissions").and_then(|p| p.get("defaultMode"));
    match mode.map(Value::as_str) {
        None | Some(Some("default" | "manual")) => Ok(()),
        Some(Some(super::BYPASS)) => Err("it turns on bypassPermissions".into()),
        Some(Some(_)) => Err("its defaultMode is not default or manual".into()),
        Some(None) => Err("its defaultMode is no mode name".into()),
    }
}

/// A session id's first 8 characters, as the board shows one.
pub(crate) fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// `s` on a line: each control character, each line or paragraph separator and each character
/// that reorders text is escaped, as [`quoted`] escapes it, so the line stays one.
/// [`crate::pick::clean`] would drop them. Nothing else is escaped: `s` can hold text that is
/// [`quoted`] already.
pub(crate) fn escaped(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if crate::pick::breaks_line(c) {
            out.extend(c.escape_debug());
        } else {
            out.push(c);
        }
    }
    out
}

/// `s` in quotes on a line, escaped as [`str::escape_debug`] does, but for `'`. A combining mark
/// that Unicode lists as Grapheme_Extend is escaped only where it starts `s`
/// (<https://doc.rust-lang.org/std/primitive.str.html#method.escape_debug>); `{:?}` escapes each.
/// Any other mark, such as U+093E, stays as it is.
fn quoted(s: &str) -> String {
    // each `\'` is a `'` it escaped, as it writes a `\` of `s` as `\\`
    format!("\"{}\"", s.escape_debug().to_string().replace("\\'", "'"))
}

/// One word on a line: one of a Claude pane's flags or of an ssh argv, a session name, folder,
/// account or session id, or the save name the user typed. It is [`quoted`], without the quotes
/// when it is not empty, holds no space and nothing in it is escaped, so it is always one word
/// there.
fn flag_word(s: &str) -> String {
    let shown = quoted(s);
    if s.is_empty() || s.contains(' ') || shown[1..shown.len() - 1] != *s {
        shown
    } else {
        s.into()
    }
}

/// Where a pane is, on a line: `<session>:<window>.<pane>`, the session a [`flag_word`].
fn place(session: &str, window: u32, pane: u32) -> String {
    format!("{}:{window}.{pane}", flag_word(session))
}

/// An account on a line, by its saved config dir: [`MAIN`] for an empty one, Claude Code's
/// default, as the accounts list names it, else a [`flag_word`]. A dir that reads [`MAIN`] is
/// [`quoted`], so this gives [`MAIN`] without quotes only for the default. A reason on the same
/// line can still show such a dir without quotes.
fn account(config: &str) -> String {
    match config {
        "" => MAIN.into(),
        MAIN => quoted(MAIN),
        dir => flag_word(dir),
    }
}

/// What a pane runs, for its line: `shell`, `claude <id8> (<account>)` then the flags it passes
/// again, or the ssh argv. The id, each flag and each word of the argv is a [`flag_word`], a flag
/// first as [`json_hidden`] shows it, and the account is as [`account`] shows it.
fn what(run: &Run) -> String {
    match run {
        Run::Shell => "shell".into(),
        Run::Claude { id, config, flags, .. } => {
            let mut s = match (id, config) {
                (None, _) => "claude".to_string(),
                (Some(id), None) => format!("claude {}", flag_word(short(id))),
                (Some(id), Some(c)) => format!("claude {} ({})", flag_word(short(id)), account(c)),
            };
            for a in flags.iter().flatten() {
                s.push(' ');
                s.push_str(&flag_word(&json_hidden(a)));
            }
            s
        }
        Run::Ssh(Some(argv)) if !argv.is_empty() => argv.iter().map(|a| flag_word(a)).collect::<Vec<_>>().join(" "),
        Run::Ssh(_) => "ssh".into(),
    }
}

/// One of a Claude pane's saved flag words, for its line: JSON typed as a value, alone or as the
/// value of a `--flag=value`, is `{...}`. The save keeps it as typed, and it can hold a token, so
/// no line shows it (#2008). Any other word is as it is.
fn json_hidden(word: &str) -> String {
    match word.split_once('=') {
        _ if super::inline_json(word) => "{...}".into(),
        Some((flag, v)) if flag.starts_with("--") && super::inline_json(v) => format!("{flag}={{...}}"),
        _ => word.into(),
    }
}

/// What the resume of a Claude pane goes without, for its line: the save's notes on what it
/// left out.
fn without(run: &Run) -> String {
    match run {
        Run::Claude { left_out, .. } if !left_out.is_empty() => {
            format!(", without {}", escaped(&left_out.join(" and ")))
        }
        _ => String::new(),
    }
}

/// Restore `save` into the live server: its plan ([`plan_on`]), then its steps one by one, each
/// failure on its own pane or window. On a server with no session every saved pane is one to
/// make, and every saved session comes from new-session (#1957). The steps write to the server
/// `w` names, whatever the plan read. A session or window tmux refuses to make is read again
/// ([`rematch`], #2429, #2431): when the session is there then, its windows are matched as a
/// live session's, and a window whose fate the read changed is tried again, once. A session whose
/// `new-session` tmux did not answer in 2 s may be there: none of its windows is made, and their
/// panes fail with that line (#2695). The report, and the exit code: 0 no pane failed, 3 some did,
/// 4 every pane to restore did.
pub(super) fn restore(w: &dyn super::World, save: &str) -> Result<(String, i32), String> {
    if w.readonly() {
        return Err("COCKPIT_READONLY is set: nothing restored".into());
    }
    let up = w.server_up()?;
    let dir = saves_dir(w, save)?;
    // the whole run: no save is made while the layout is half restored
    let _held = super::lock(&dir, libc::LOCK_EX)?;
    let mut p = plan_on(w, up, &dir, save)?;
    let mut to_make: BTreeSet<String> = p
        .windows
        .iter()
        .filter(|win| matches!(win.fate, WindowFate::Add { new_session: true, .. }))
        .map(|win| win.session.clone())
        .collect();
    let mut made_sessions = BTreeSet::new();
    let of = p.windows.iter().flat_map(|win| &win.panes).filter(|pn| starts_claude(pn)).count();
    let mut starts = Starts { n: 0, of };
    // the windows tried again after a refusal, each once
    let mut retried = BTreeSet::new();
    // the sessions whose new-session tmux did not answer, and its line
    let mut late_sessions: BTreeMap<String, String> = BTreeMap::new();
    // by index, as a window tmux refused runs again
    let mut k = 0;
    while k < p.windows.len() {
        let win = &mut p.windows[k];
        if let Some(said) = late_sessions.get(&win.session) {
            for pn in 0..win.panes.len() {
                if matches!(win.panes[pn].fate, PaneFate::Restore { .. } | PaneFate::Running { .. }) {
                    unstarted(win, pn, said.clone(), &mut starts);
                }
            }
            k += 1;
            continue;
        }
        let new_session = to_make.contains(&win.session) && !made_sessions.contains(&win.session);
        match add_window(w, win, new_session, &mut starts) {
            Added::Made if new_session => {
                made_sessions.insert(win.session.clone());
            }
            Added::Made | Added::NotMade => {}
            Added::LateSession(said) => {
                late_sessions.insert(win.session.clone(), said);
            }
            Added::Refused { said, made } => {
                let again = if retried.insert(k) { rematch(w, &p.windows, k) } else { Ok(None) };
                match again {
                    // a read that gives the fate tmux refused tells nothing new
                    Ok(Some((fates, live))) if learned(&p.windows[k].fate, &fates[0]) => {
                        to_make.remove(&p.windows[k].session);
                        refate(&mut p.windows, k, made[0], fates, &live, &mut starts);
                        continue;
                    }
                    Ok(_) => fail_made(&mut p.windows[k], &made, said, &mut starts),
                    Err(why) => fail_made(&mut p.windows[k], &made, format!("{said}, and {why}"), &mut starts),
                }
            }
        }
        k += 1;
    }
    let count = |f: fn(&PaneFate) -> bool| p.windows.iter().flat_map(|win| &win.panes).filter(|pn| f(&pn.fate)).count();
    let restored = count(|f| matches!(f, PaneFate::Restore { .. }));
    let failed = count(|f| matches!(f, PaneFate::Fail(_)));
    let code = match (failed, restored) {
        (0, _) => 0,
        (_, 0) => 4,
        _ => 3,
    };
    let mut report = lines(&p, true);
    if let Some(file) = w.var("COCKPIT_ACTION").filter(|f| !f.is_empty()) {
        match pass_on(w, &p, &file) {
            Ok(None) => {}
            Ok(Some(note)) => report.push_str(&format!("{note}\n")),
            Err(why) => report.push_str(&format!("the session to attach to was not passed on: {why}\n")),
        }
    }
    if let Err(why) = keep(&dir, &p.save, &report) {
        report.push_str(&format!("the report was not kept: {why}\n"));
    }
    Ok((report, code))
}

/// `switch $<id>` to `file` (`$COCKPIT_ACTION`), the line the sessions picker writes, for `tm`
/// to attach to (#1691 task 4): the save's first session, in the save's order, that the server
/// has after the restore. Nothing when it has none of them. When that is not the save's first
/// session, a line for the report says so.
fn pass_on(w: &dyn super::World, p: &Plan, file: &str) -> Result<Option<String>, String> {
    let live = sessions(w)?;
    let found = p.windows.iter().find_map(|win| live.iter().find(|(_, name)| *name == win.session));
    let (Some((id, name)), Some(first)) = (found, p.windows.first()) else {
        return Ok(None);
    };
    let act = crate::sessions::Act {
        line: format!("switch {id}"),
        text: None,
        expect: None,
    };
    crate::sessions::emit(&act, Some(file)).map_err(|e| format!("cannot write {}: {e}", crate::store::shown(Path::new(file))))?;
    let first = &first.session;
    Ok((name != first).then(|| {
        let (first, name) = (quoted(first), quoted(name));
        format!("the save's first session {first} is not there: the session to attach to is {name}")
    }))
}

/// The server's sessions, each its id and name, off one listing read again while tmux cuts it
/// ([`crate::data::rows_by`]), through the world: the ones [`pass_on`] passes the attach on to,
/// and the one that tells [`make`] a session closed with its only pane (#2746). `Err` is the
/// report's words for a read that failed or was cut three times.
fn sessions(w: &dyn super::World) -> Result<Vec<(String, String)>, String> {
    let fields = "#{session_id}\u{1f}#{session_name}";
    let said =
        crate::data::rows_by(|a| w.tmux(a), &["list-sessions"], fields, "session listing", "session listing").map_err(|e| match e {
            Reread::Tmux(e) => format!("tmux did not list its sessions: {}", escaped(&e.to_string())),
            Reread::Cut(why) | Reread::Bad(why) => why,
        })?;
    Ok(said
        .iter()
        .filter_map(|l| l.split_once('\u{1f}'))
        .map(|(id, name)| (id.to_string(), name.to_string()))
        .collect())
}

/// The last restore's report, beside the saves for `tm` and the picker (#1691 tasks 4-5): its
/// first line names the save. Under the folder's lock, so one restore writes it at a time; a
/// save's name never matches it ([`super::saves`]).
const REPORT: &str = "last-restore.txt";

/// The first line's words, before the save's name.
const REPORT_OF: &str = "restore of ";

pub(super) fn keep(dir: &Path, save: &str, report: &str) -> Result<(), String> {
    let body = format!("{REPORT_OF}{save}\n{report}");
    let tmp = dir.join(format!(".{REPORT}.new"));
    crate::store::replace_file(dir, &tmp, &dir.join(REPORT), body.as_bytes())
        .map_err(|(path, e)| format!("{}: {e}", crate::store::shown(&path)))
}

/// The last restore's report as [`keep`] left it: the save it was of, its lines, and when it was
/// kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub save: String,
    pub body: String,
    /// When it was kept, in ms since the epoch.
    pub ms: u64,
}

/// The report in `dir`, `None` when no restore kept one. A report is a small file: read as a
/// save is ([`crate::board::read_small`]), never through a link.
pub(super) fn report(dir: &Path) -> Result<Option<Report>, String> {
    let path = dir.join(REPORT);
    let shown = crate::store::shown(&path);
    let meta = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{shown}: {e}")),
        Ok(m) => m,
    };
    let text = crate::board::read_small(&path, super::SAVE_MAX).map_err(|why| format!("{shown}: {why}"))?;
    let (first, body) = text.split_once('\n').unwrap_or((&text, ""));
    let save = first
        .strip_prefix(REPORT_OF)
        .ok_or_else(|| format!("{shown} does not start with \"{REPORT_OF}\""))?;
    let ms = meta
        .modified()
        .map_err(|e| format!("{shown}: its time cannot be read: {e}"))?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| format!("{shown}: its time is before 1970"))?
        .as_millis() as u64;
    Ok(Some(Report {
        save: save.to_string(),
        body: body.to_string(),
        ms,
    }))
}

/// How long a restore waits for a Claude or ssh pane to run before it starts the next one, and
/// `cockpit-tui resume restart` for its pane's new claude (#2671).
pub(crate) const START_WAIT: Duration = Duration::from_secs(30);
pub(crate) const START_POLL: Duration = Duration::from_millis(250);

/// The Claude panes a restore starts, one at a time: `n` started so far of `of`.
struct Starts {
    n: usize,
    of: usize,
}

/// Whether making `p` starts a Claude Code conversation (not a shell standing in for one).
fn starts_claude(p: &PanePlan) -> bool {
    matches!(p.fate, PaneFate::Restore { .. }) && matches!(p.run, Run::Claude { .. })
}

/// After tmux refused the `new-session` or `new-window` that makes `windows[k]`: the server
/// read again. When its session is there now, as when another client (tmux-continuum) made it,
/// or a window at the planned index, during the restore, the session's windows are matched
/// against the read as a live session's are ([`session_fates`]). A window before `k` that this
/// restore made enters at the index it was made at, and one that was there at its index, so each
/// claims its own live window first. That is exact for a window tmux names. A window from `k` on
/// carries the sessions its Claudes ran, so one tmux names matches by them, as the plan's does
/// (#2453). A window named by hand matches by its name at the lowest index that holds it, so when
/// another client made one of that name below it, that one is claimed instead (#2431, case 2). One
/// with no window made stays out. The fates of the session's windows from `k` on, and the read;
/// `None` when the session is not there. A read that fails or leaves rows out is the error:
/// nothing takes its place.
fn rematch(w: &dyn super::World, windows: &[WindowPlan], k: usize) -> Result<Option<Rematched>, String> {
    let session = &windows[k].session;
    let (live, left_out) = w.panes().map_err(|e| format!("the live read after it failed: {e}"))?;
    if left_out > 0 {
        return Err(format!("the live read after it {}", super::left_out_rows(left_out)));
    }
    if !live.iter().any(|l| l.session == *session) {
        return Ok(None);
    }
    // the fields the match reads, each window's plan index first
    let saved: Vec<(usize, SavedWindow)> = windows
        .iter()
        .enumerate()
        .filter(|(_, win)| win.session == *session)
        .filter_map(|(i, win)| {
            let index = match win.fate {
                _ if i >= k => win.saved_index,
                WindowFate::There { index } => index,
                WindowFate::Add { index, .. } if win.panes.iter().any(|pn| !matches!(pn.fate, PaneFate::Fail(_))) => index,
                WindowFate::Add { .. } | WindowFate::Split { .. } => return None,
            };
            let fields = SavedWindow {
                index,
                name: win.name.clone(),
                auto_name: win.auto_name,
                layout: String::new(),
                ids: if i >= k { claude_ids(&win.panes) } else { Vec::new() },
                panes: Vec::new(),
            };
            Some((i, fields))
        })
        .collect();
    let (at, saved): (Vec<usize>, Vec<SavedWindow>) = saved.into_iter().unzip();
    let fates = session_fates(session, &saved, &live).map_err(|why| format!("its windows were not matched again: {why}"))?;
    let from_k = at.iter().zip(fates).filter(|(i, _)| **i >= k).map(|(_, fate)| fate).collect();
    Ok(Some((from_k, live)))
}

/// What [`rematch`] gives: the fates of the session's windows from `k` on, and the read.
type Rematched = (Vec<WindowFate>, Vec<LayoutPane>);

/// Whether `now`, the fate the read after tmux refused a window at fate `was` gives, tells
/// something new of it (#2431): it is there, or to be added at another index, or into a session
/// that is there now.
fn learned(was: &WindowFate, now: &WindowFate) -> bool {
    let added = |f: &WindowFate| match *f {
        WindowFate::Add { index, new_session, .. } => Some((index, new_session)),
        WindowFate::There { .. } | WindowFate::Split { .. } => None,
    };
    added(was) != added(now)
}

/// [`rematch`]'s `fates` for the windows from `k` on of the session of `windows[k]`, whose pane
/// `first` was announced before the refusal. A window there now takes [`there_fates`] against
/// the read `live`, and its Claudes come off the progress total. A window whose Claudes run in two
/// live windows fails its panes, as the plan does. A window to add keeps its panes' fates, and
/// `windows[k]` loses the notes its refused write left.
fn refate(windows: &mut [WindowPlan], k: usize, first: usize, fates: Vec<WindowFate>, live: &[LayoutPane], starts: &mut Starts) {
    // the pane announced before the refusal is announced again, or not at all
    if starts_claude(&windows[k].panes[first]) {
        starts.n -= 1;
    }
    // the refused write's notes: no step of it ran (#2429)
    windows[k].notes.clear();
    let session = windows[k].session.clone();
    for (win, fate) in windows[k..].iter_mut().filter(|win| win.session == session).zip(fates) {
        match fate {
            WindowFate::There { index } => {
                starts.of -= win.panes.iter().filter(|pn| starts_claude(pn)).count();
                win.panes.iter_mut().for_each(|pn| pn.fate = PaneFate::There { missing: None });
                there_fates(win, index, live);
            }
            // #2453: its panes fail as the plan's do, and a Claude each would start comes off
            WindowFate::Split { ref at } => {
                let why = split(at);
                for pn in 0..win.panes.len() {
                    unstarted(win, pn, why.clone(), starts);
                }
            }
            WindowFate::Add { .. } => {}
        }
        win.fate = fate;
    }
}

/// The panes `made` of `win` fail with `why` before their window is made: the first, whose
/// progress line was printed, as it is, and the rest off the progress total.
fn fail_made(win: &mut WindowPlan, made: &[usize], why: String, starts: &mut Starts) {
    let Some((&first, rest)) = made.split_first() else { return };
    win.panes[first].fate = PaneFate::Fail(why.clone());
    for &k in rest {
        unstarted(win, k, why.clone(), starts);
    }
}

/// Pane `k` of `win` fails before it is made: a Claude it would have started comes off the
/// progress total.
fn unstarted(win: &mut WindowPlan, k: usize, why: String, starts: &mut Starts) {
    if starts_claude(&win.panes[k]) {
        starts.of -= 1;
    }
    win.panes[k].fate = PaneFate::Fail(why);
}

/// The progress line before pane `k` of `win` is made, when it starts a Claude.
fn announce(w: &dyn super::World, win: &WindowPlan, k: usize, starts: &mut Starts) {
    if starts_claude(&win.panes[k]) {
        starts.n += 1;
        let at = place(&win.session, win.saved_index, win.panes[k].saved_index);
        w.progress(&format!("starting Claude {} of {}: {at}", starts.n, starts.of));
    }
}

/// After pane `k` of `win` is made as tmux pane `pane`: when it starts a Claude or ssh, wait until
/// it runs, so the next one starts after it. A Claude runs once its SessionStart hook marks the
/// pane with its id, and ssh once tmux names the pane's command ssh, by the rule `layout save`
/// reads it by ([`crate::data::is_ssh`]). A pane that closes first fails: with the fault of its
/// folder when [`folder_reason`] finds one, as its own `cd` then stopped it
/// ([`crate::resume::in_folder`], #1796), else as one that ended. One not running in
/// [`START_WAIT`] is a note. Whether the pane is still there.
fn await_start(w: &dyn super::World, win: &mut WindowPlan, k: usize, pane: &str) -> bool {
    let Some((what, id)) = waited(&win.panes[k]) else {
        return true;
    };
    // counted reads, not the clock: a restore runs at boot, when the clock may step
    let reads = START_WAIT.as_millis() / START_POLL.as_millis();
    for read in 0..=reads {
        let runs = match &id {
            Some(id) => w.pane_session(pane).map(|s| s.map(|s| s == *id)),
            None => w.pane_command(pane).map(|c| c.map(|c| crate::data::is_ssh(&c))),
        };
        match runs {
            Ok(Some(true)) => return true,
            Ok(Some(false)) => {}
            Ok(None) => {
                closed(win, k);
                return false;
            }
            Err(said) => {
                win.notes.push(format!("{what} in {pane}: its start could not be read: {said}"));
                return true;
            }
        }
        if read < reads {
            w.sleep(START_POLL);
        }
    }
    let secs = START_WAIT.as_secs();
    win.notes.push(format!("{what} in {pane} did not start in {secs} s"));
    true
}

/// What [`add_window`] did with a window.
enum Added {
    Made,
    NotMade,
    /// tmux refused the `new-session` or `new-window` that makes it, in these words, after
    /// `tmux: `. No pane of `made`, the panes to make, has failed yet: the caller reads the server
    /// again ([`rematch`]). A write tmux did not answer is never this: the window may still land,
    /// so it is not made again ([`Unmade::Late`], #2695).
    Refused {
        said: String,
        made: Vec<usize>,
    },
    /// tmux did not answer the `new-session` that makes it in 2 s, so the session may be there:
    /// its panes failed with this line, and the caller makes no other window of that session
    /// (#2695).
    LateSession(String),
}

/// The steps of one window the plan adds, each failure on its pane or in the window's notes.
fn add_window(w: &dyn super::World, win: &mut WindowPlan, new_session: bool, starts: &mut Starts) -> Added {
    let WindowFate::Add { index, .. } = win.fate else {
        return Added::NotMade;
    };
    // each pane to make and its command; one whose command cannot be built fails alone
    let mut made: Vec<usize> = Vec::new();
    let mut command: Vec<Option<String>> = vec![None; win.panes.len()];
    for (k, pane) in win.panes.iter_mut().enumerate() {
        if !matches!(pane.fate, PaneFate::Restore { .. } | PaneFate::Running { .. }) {
            continue;
        }
        match command_of(w, pane) {
            Ok(c) => {
                command[k] = c;
                made.push(k);
            }
            // only the claude program and, #2612, an anthropic-none that cannot be made or holds
            // anything are refused here, as the plan failed a pane with no flags to pass: every
            // Claude pane fails alike and no progress line is printed, so the total stays as it is
            Err(why) => pane.fate = PaneFate::Fail(why),
        }
    }
    let at = index.to_string();
    let target = format!("={}:{at}", win.session);
    // tmux reads -s, -n and -c as formats; a target it takes as it is
    let fesc = crate::branch::fesc;
    // only a pane to make reads its own, and the plan checked that one
    let dir: Vec<String> = win
        .panes
        .iter()
        .map(|p| match &p.fate {
            PaneFate::Restore { folder, .. } | PaneFate::Running { folder, .. } => fesc(folder),
            _ => String::new(),
        })
        .collect();
    let size = layout_size(&win.layout).filter(|_| new_session);
    if new_session && size.is_none() && !made.is_empty() {
        let layout = quoted(&win.layout);
        win.notes
            .push(format!("made at tmux's default size: the saved layout {layout} gives none"));
    }
    // the window from its first pane, alone in it while its Claude or ssh is waited for: one that
    // ends closes the window (and a new session) with it, so the next pane makes it again
    let (wid, mut panes) = loop {
        let Some(&first) = made.first() else {
            return Added::NotMade;
        };
        let mut args: Vec<String> = if new_session {
            vec!["new-session".into(), "-d".into(), "-s".into(), fesc(&win.session)]
        } else {
            vec!["new-window".into(), "-d".into(), "-t".into(), target.clone()]
        };
        if !win.auto_name {
            args.extend(["-n".into(), fesc(&win.name)]);
        }
        args.extend(["-c".into(), dir[first].clone()]);
        if let Some((x, y)) = size {
            args.extend(["-x".into(), x.to_string(), "-y".into(), y.to_string()]);
        }
        args.extend(command[first].clone());
        announce(w, win, first, starts);
        let find = if new_session { Find::Session } else { Find::Index(&at) };
        let found = match make(w, &args, &win.session, find) {
            Ok(found) => found,
            Err(Unmade::Refused(said)) => return Added::Refused { said, made },
            Err(Unmade::Late(said)) => {
                fail_made(win, &made, said.clone(), starts);
                return if new_session { Added::LateSession(said) } else { Added::NotMade };
            }
            Err(Unmade::Unlisted(why)) => {
                fail_made(win, &made, format!("not made: {why}"), starts);
                return Added::NotMade;
            }
            Err(Unmade::Lost(why)) => {
                for &k in &made[1..] {
                    unstarted(win, k, format!("no window to split into: {why}"), starts);
                }
                win.notes
                    .push(format!("made, but {why}, so its layout, place and names are not set"));
                return Added::Made;
            }
        };
        let Some(new) = found else {
            closed(win, first);
            made.remove(0);
            continue;
        };
        if new_session && new.index != at {
            if let Err(e) = write(w, &["move-window", "-s", &new.window, "-t", &target].map(String::from)) {
                win.notes.push(e.refused_as(|s| format!("left at {}: tmux: {s}", new.index)));
            }
        }
        if await_start(w, win, first, &new.pane) {
            break (new.window, vec![(first, new.pane)]);
        }
        made.remove(0);
    };
    for &k in &made[1..] {
        let last = panes.last().map(|(_, id)| id.clone()).unwrap_or_default();
        let mut split = ["split-window", "-d", "-t", &last, "-c", &dir[k]].map(String::from).to_vec();
        split.extend(command[k].clone());
        announce(w, win, k, starts);
        match make(w, &split, &win.session, Find::Window(wid.as_str())) {
            Ok(Some(new)) => {
                if await_start(w, win, k, &new.pane) {
                    panes.push((k, new.pane));
                    // each split halves the pane made last: tiled gives the next one room (#2406),
                    // and the saved layout below still gives the window its shape and size
                    if let Err(e) = write(w, &["select-layout", "-t", &wid, "tiled"].map(String::from)) {
                        let at = place(&win.session, win.saved_index, win.panes[k].saved_index);
                        win.notes
                            .push(e.refused_as(|s| format!("not rebalanced after pane {at}: tmux: {s}")));
                    }
                }
            }
            Ok(None) => closed(win, k),
            Err(Unmade::Refused(said) | Unmade::Late(said)) => win.panes[k].fate = PaneFate::Fail(said),
            Err(Unmade::Unlisted(why)) => win.panes[k].fate = PaneFate::Fail(format!("not made: {why}")),
            Err(Unmade::Lost(why)) => win.panes[k].fate = PaneFate::Fail(format!("made, but {why}")),
        }
    }
    if let Err(e) = write(w, &["select-layout", "-t", &wid, &win.layout].map(String::from)) {
        win.notes.push(e.refused_as(|s| format!("layout not applied: tmux: {s}")));
    }
    for (k, id) in panes {
        let p = &win.panes[k];
        if p.role.is_empty() || !matches!(p.fate, PaneFate::Restore { role_held_by: None, .. }) {
            continue;
        }
        // a name set by hand may end in `;`, which tmux would read as the end of the command (#1908)
        let role = crate::branch::semi_esc(p.role.clone());
        if let Err(e) = write(w, &["set", "-p", "-t", &id, "@cockpit_role", &role].map(String::from)) {
            // the late line names the role and the pane too, as the refused one does
            let role = quoted(&p.role);
            win.notes.push(match e {
                WriteError::Late(_) => format!("role {role} on {id}: {e}"),
                e => format!("role {role} not set on {id}: tmux: {e}"),
            });
        }
    }
    Added::Made
}

/// One tmux write, and why it failed ([`WriteError`]).
fn write(w: &dyn super::World, args: &[String]) -> Result<(), WriteError> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    w.write(&args).map(drop)
}

/// What pane `p` runs that the restore waits for ([`await_start`]), as the report names it, with
/// the session id a Claude's pane is marked with. `None` for a pane not waited for.
fn waited(p: &PanePlan) -> Option<(String, Option<String>)> {
    match (&p.fate, &p.run) {
        (PaneFate::Restore { .. }, Run::Claude { id: Some(id), .. }) => Some((format!("claude {}", short(id)), Some(id.clone()))),
        (PaneFate::Restore { .. }, Run::Ssh(Some(_))) => Some(("ssh".to_string(), None)),
        _ => None,
    }
}

/// Pane `k` of `win`, made, closed before it ran, found so by [`await_start`] or by the listing
/// after its write ([`make`]): it fails with the fault of its folder when [`folder_reason`] finds
/// one, as its own `cd` then stopped it ([`crate::resume::in_folder`], #1796), else as what it
/// runs ([`waited`]) that ended, or with [`LISTED_GONE`].
fn closed(win: &mut WindowPlan, k: usize) {
    let p = &win.panes[k];
    let folder = match &p.fate {
        PaneFate::Restore { folder, .. } | PaneFate::Running { folder, .. } => folder.as_str(),
        _ => "",
    };
    let ended = waited(p).map_or_else(
        || LISTED_GONE.to_string(),
        |(what, _)| format!("{what} ended before it started: its pane closed"),
    );
    let why = folder_reason(folder, p.home).unwrap_or(ended);
    win.panes[k].fate = PaneFate::Fail(why);
}

/// What a pane none of whose program is waited for ([`waited`]) says when it closed before the
/// listing after its write ([`make`]), when its folder is fine.
const LISTED_GONE: &str = "its pane closed before tmux listed it";

/// One pane of [`make`]'s listing.
struct Listed {
    window: String,
    index: String,
    pane: String,
}

/// Why [`make`] found nothing it made.
enum Unmade {
    /// The listing before the write failed, in these words: nothing was made.
    Unlisted(String),
    /// tmux refused the write, in its words after `tmux: `: nothing is listed after it.
    Refused(String),
    /// tmux did not answer the write in 2 s, and the listing after it found nothing it made, or,
    /// for a new-session, with no listing, in [`late_line`]'s words: it may still land, so nothing
    /// makes it again (#2695).
    Late(String),
    /// tmux made it, but the listing after it names no one pane: why.
    Lost(String),
}

/// Where [`make`] finds the pane it made, among the panes of the session the restore writes to.
#[derive(Clone, Copy)]
enum Find<'a> {
    /// A `new-session`: the session is not there before it, so each pane of it is new.
    Session,
    /// A `new-window` at this index: tmux refuses an index in use, so a new pane at it is the
    /// window's.
    Index(&'a str),
    /// A `split-window` into this window.
    Window(&'a str),
}

/// Write `args`, a `new-session`, `new-window` or `split-window` that makes one pane in
/// `session`, between two listings of that session's panes, and find the pane it made (#2746):
/// the one pane the second listing has and the first has not, where `find` says. A new session
/// has no listing before: it is not there yet. tmux never gives an id twice, and the listing holds
/// ids alone, so no name can break its rows. No `-P`: tmux cuts its `-F` answer by its format
/// time limit and makes the pane all the same, so an id read from it can be lost while the pane
/// is there. `None` when there is no such pane: it closed before the second listing. tmux refuses
/// to list a session that closed with its only pane, as a new session's first pane or a new window
/// of a session of no other window closes it: a refused second listing is `None` too when the
/// server's [`sessions`] hold no `session`, and [`Unmade::Lost`] when they hold it or cannot be
/// read. Two or more new panes are [`Unmade::Lost`], naming them: none is taken by a guess. A write
/// tmux did not answer in 2 s is listed after as well (#2695): the one new pane found where `find`
/// says is the one it made. When it finds none, or the listing fails, the write is
/// [`Unmade::Late`], as it may still land. A `new-session` tmux did not answer is [`Unmade::Late`]
/// with no listing: with none before it, every pane of the session would count as new, another
/// client's too. Three cases are left, each inside those 2 s: a window another client made at a
/// `new-window`'s index is taken for the new one, a pane another client split into the window is
/// taken for a split's, and so is a pane of an earlier late split of this restore's that lands
/// then.
fn make(w: &dyn super::World, args: &[String], session: &str, find: Find) -> Result<Option<Listed>, Unmade> {
    let before = match find {
        Find::Session => Vec::new(),
        Find::Index(_) | Find::Window(_) => listing(w, session).map_err(|e| Unmade::Unlisted(crate::data::listing_why(e)))?,
    };
    let panes: BTreeSet<&str> = before.iter().map(|l| l.pane.as_str()).collect();
    let of = |l: &Listed| match find {
        Find::Session => true,
        Find::Index(index) => l.index == index,
        Find::Window(wid) => l.window == wid,
    };
    let late = match write(w, args) {
        Ok(()) => None,
        Err(e @ WriteError::Late(_)) if matches!(find, Find::Session) => return Err(Unmade::Late(late_line(e, find))),
        Err(e @ WriteError::Late(_)) => Some(e),
        Err(WriteError::Refused(s)) => return Err(Unmade::Refused(format!("tmux: {s}"))),
    };
    let after = match listing(w, session) {
        Ok(after) => after,
        Err(e) => {
            if let Some(late) = late {
                return Err(Unmade::Late(late_line(late, find)));
            }
            let gone = matches!(e, Reread::Tmux(_)) && sessions(w).is_ok_and(|live| !live.iter().any(|(_, name)| name == session));
            return if gone {
                Ok(None)
            } else {
                Err(Unmade::Lost(crate::data::listing_why(e)))
            };
        }
    };
    let mut new: Vec<Listed> = after.into_iter().filter(|l| of(l) && !panes.contains(l.pane.as_str())).collect();
    if new.len() > 1 {
        let what = match find {
            Find::Session => "the new session".to_string(),
            Find::Index(_) => "the new window".to_string(),
            Find::Window(wid) => format!("window {wid}"),
        };
        let ids: Vec<&str> = new.iter().map(|l| l.pane.as_str()).collect();
        return Err(Unmade::Lost(format!(
            "tmux listed {} new panes in {what}: {}",
            ids.len(),
            ids.join(" ")
        )));
    }
    match (new.pop(), late) {
        (None, Some(e)) => Err(Unmade::Late(late_line(e, find))),
        (found, _) => Ok(found),
    }
}

/// A write tmux did not answer in 2 s whose pane [`make`] did not find: it may still land, so the
/// line tells the user to look for what `find` makes before they restore again (#2695).
fn late_line(e: WriteError, find: Find) -> String {
    let what = match find {
        Find::Session => "the session",
        Find::Index(_) => "the window",
        Find::Window(_) => "the pane",
    };
    format!("{e}, so {what} may be there: look before you restore again")
}

/// Each pane of `session` but cockpit's popups, for [`make`]: [`crate::data::pane_listing_by`]
/// of `list-panes -s`, through the world, read again while tmux cuts it, each cut a line in the
/// log labelled `restore panes` (#2699); a row in no known shape
/// is [`Reread::Bad`]. `-s` lists each pane of the session once, where `-a` lists a
/// window of a session group once per session of the group, and leaves out the windows of every
/// other session. The target ends in `:`, so a name that ends in `;` is not read as the end of
/// the command.
fn listing(w: &dyn super::World, session: &str) -> Result<Vec<Listed>, Reread> {
    let fields = "#{window_id}\u{1f}#{window_index}\u{1f}#{pane_id}";
    let target = format!("={session}:");
    let rows = crate::data::pane_listing_by(|a| w.tmux(a), "restore panes", &["-s", "-t", target.as_str()], fields, '\u{1f}')?;
    let row = |row: &String| {
        let mut f = row.splitn(3, '\u{1f}');
        Some(Listed {
            window: f.next()?.into(),
            index: f.next()?.into(),
            pane: f.next()?.into(),
        })
    };
    rows.iter()
        .map(|r| row(r).ok_or_else(|| Reread::Bad(format!("tmux listed a pane in no known shape: {}", quoted(r)))))
        .collect()
}

/// What a pane the restore makes runs: the resume of its conversation under its account
/// ([`crate::resume::resume_line`]), or its ssh argv, each word quoted. Either enters the folder
/// the pane starts in itself ([`crate::resume::in_folder`], #1796), with no message: the report says
/// why a pane failed. Nothing for a shell, or one standing in for a conversation that runs already.
/// `Err` as [`crate::resume::resume_line`] refuses, never a command without the flags.
fn command_of(w: &dyn super::World, p: &PanePlan) -> Result<Option<String>, String> {
    let PaneFate::Restore { folder, .. } = &p.fate else {
        return Ok(None);
    };
    match &p.run {
        Run::Claude {
            id: Some(id),
            config: Some(config),
            flags,
            ..
        } => crate::resume::resume_line(
            id,
            config,
            flags,
            folder,
            &w.claude(),
            w.var("XDG_STATE_HOME").as_deref(),
            w.var("HOME").as_deref(),
        ),
        Run::Ssh(Some(argv)) => {
            let words = argv.iter().map(|a| crate::msg::sh_quote(a)).collect::<Vec<_>>().join(" ");
            Ok(Some(crate::resume::in_folder(folder, "", &words)))
        }
        _ => Ok(None),
    }
}

/// A window layout's size: `<csum>,<w>x<h>,...` (tmux 3.8 and before), or the `"w"` and `"h"` of
/// a JSON one's `"L"` (tmux master).
fn layout_size(layout: &str) -> Option<(u32, u32)> {
    if layout.starts_with('{') {
        let v: Value = serde_json::from_str(layout).ok()?;
        let n = |k: &str| u32::try_from(v["L"][k].as_u64()?).ok();
        return Some((n("w")?, n("h")?));
    }
    let (x, y) = layout.split(',').nth(1)?.split_once('x')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// One line per saved pane, then a line per window added elsewhere, made with fewer panes or
/// not made, then the counts.
pub(super) fn plan_lines(p: &Plan) -> String {
    lines(p, false)
}

/// The plan's lines, or a restore's once `done`, in the past tense with its notes. Whatever the
/// save holds, each stays one line. A session name, a folder, one of a Claude pane's flags and a
/// word of an ssh argv are each a [`flag_word`]. So is a session id, except on an
/// `already running` line, where [`pane_fate`] has checked it. An account is as [`account`]
/// shows it, a role or a window's name is [`quoted`], and a reason or a note is [`escaped`].
fn lines(p: &Plan, done: bool) -> String {
    let word = |plan: &'static str, past: &'static str| if done { past } else { plan };
    let (mut out, mut notes) = (String::new(), String::new());
    let (mut restore, mut there, mut fail, mut total, mut homes) = (0, 0, 0, 0, 0);
    for w in &p.windows {
        let mut made = 0;
        for pane in &w.panes {
            total += 1;
            // #2406: a folder read from the transcript, on a line that names it or a failure
            let read = match &pane.run {
                Run::Claude { dir_read: true, .. } => ", folder from its transcript",
                _ => "",
            };
            // #2689: a pane that starts in your home folder, none being saved for it
            let home = if pane.home { ", in your home folder: none was saved" } else { "" };
            let line = match &pane.fate {
                PaneFate::Restore { role_held_by, folder } => {
                    (restore, made, homes) = (restore + 1, made + 1, homes + usize::from(pane.home));
                    let held = role_held_by
                        .as_ref()
                        .map_or(String::new(), |by| format!(", role {} held by {by}, left off", quoted(&pane.role)));
                    let without = without(&pane.run);
                    let folder = flag_word(folder);
                    format!(
                        "{}: {} in {folder}{home}{read}{without}{held}",
                        word("restore", "restored"),
                        what(&pane.run)
                    )
                }
                PaneFate::Running { at, folder } => {
                    (there, made, homes) = (there + 1, made + 1, homes + usize::from(pane.home));
                    let id = match &pane.run {
                        Run::Claude { id: Some(id), .. } => short(id),
                        _ => "",
                    };
                    format!("already running in {at}: claude {id}, a shell in {}{home}", flag_word(folder))
                }
                PaneFate::Fail(why) => {
                    fail += 1;
                    format!("{}: {} ({}){read}", word("fail", "failed"), escaped(why), what(&pane.run))
                }
                PaneFate::Resumed { id, at } => {
                    there += 1;
                    format!("already there, claude {} runs in {at}", flag_word(id))
                }
                PaneFate::There { missing } => {
                    there += 1;
                    missing.as_ref().map_or("already there".into(), |id| {
                        format!("already there, no claude {} in it", flag_word(id))
                    })
                }
            };
            out.push_str(&format!("{}  {line}\n", place(&w.session, w.saved_index, pane.saved_index)));
        }
        if let WindowFate::Add { index, held_by, .. } = &w.fate {
            let at = format!("{}:{}", flag_word(&w.session), w.saved_index);
            if made == 0 && !w.panes.is_empty() {
                let none = word("fails: no pane to restore", "failed: no pane restored");
                notes.push_str(&format!("{at}    {none}\n"));
                continue;
            }
            if let Some(by) = held_by {
                let add = word("add", "added");
                // whether this restore makes the holder is not known yet when its index is taken
                let ours = if by.added { ", a window of this save" } else { "" };
                let (i, name) = (w.saved_index, quoted(&by.name));
                notes.push_str(&format!("{at}    {add} at {index}: index {i} held by {name}{ours}\n"));
            }
            if made < w.panes.len() {
                notes.push_str(&format!("{at}    layout from the save, {made} of {} panes\n", w.panes.len()));
            }
            for note in &w.notes {
                notes.push_str(&format!("{at}    {}\n", escaped(note)));
            }
        }
    }
    let (r, f) = (word("restore", "restored"), word("fail", "failed"));
    // #2689: tm's attach line shows this line alone, so it names the panes in your home folder
    let homes = match homes {
        0 => String::new(),
        n => format!(", {n} in your home folder"),
    };
    format!("{out}{notes}{r} {restore} of {total} panes, {there} already there or running, {fail} {f}{homes}\n")
}

#[derive(Debug, PartialEq)]
pub(super) enum WindowFate {
    /// A live window is this one; nothing in it changes.
    There { index: u32 },
    /// Made at `index`; `held_by` is the window at the saved index when that one was taken;
    /// `new_session` for the first window of a session that is not live.
    Add {
        index: u32,
        held_by: Option<Holder>,
        new_session: bool,
    },
    /// Its Claudes run in more than one live window, at `at`: not made, and its panes say so
    /// (#2453).
    Split { at: Vec<u32> },
}

/// The window that holds the index a saved window wants: its name, and whether it is a window of
/// the save rather than a live one (`added`). The plan takes such a window's index before it
/// checks its panes.
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Holder {
    pub name: String,
    pub added: bool,
}

/// Each saved window's fate against the live panes, in the save's order. A session matches by
/// name, its windows as [`session_fates`] matches them.
pub(super) fn windows(save: &Value, live: &[LayoutPane]) -> Result<Vec<WindowPlan>, String> {
    let mut out = Vec::new();
    for s in save["sessions"].as_array().ok_or("the save holds no sessions")? {
        let session = s["name"].as_str().ok_or("a session of the save has no name")?;
        let saved = s["windows"]
            .as_array()
            .ok_or_else(|| format!("session {} of the save holds no windows", flag_word(session)))?
            .iter()
            .map(|w| saved_window(session, w))
            .collect::<Result<Vec<_>, _>>()?;
        let fates = session_fates(session, &saved, live)?;
        for (w, fate) in saved.into_iter().zip(fates) {
            out.push(WindowPlan {
                session: session.to_string(),
                saved_index: w.index,
                name: w.name,
                auto_name: w.auto_name,
                layout: w.layout,
                fate,
                panes: w.panes,
                notes: Vec::new(),
            });
        }
    }
    Ok(out)
}

/// The fate of each of one session's saved windows against the live panes, in the save's order.
/// A window named by hand matches by its name wherever it is. One tmux names (`auto_name`) whose
/// panes ran Claude Code matches the live window that runs one of their sessions
/// ([`conversation`]) wherever it is (#2453), and with two it is
/// [`WindowFate::Split`]. With none anywhere, its claudes exited: it is the live window at its
/// index when no claude runs in that one, and else it is added. One whose claude runs in a live
/// window matched already, as a pane joined to another window, is added. One tmux names with no
/// Claude session matches by its index. A live window matches one saved window at most: a name
/// first, then a session, then an index.
fn session_fates(session: &str, saved: &[SavedWindow], live: &[LayoutPane]) -> Result<Vec<WindowFate>, String> {
    // the session's live windows, index to name; the planned ones join them
    let mut held: BTreeMap<u32, Holder> = BTreeMap::new();
    for p in live.iter().filter(|p| p.session == session) {
        held.entry(p.window).or_insert_with(|| Holder {
            name: p.window_name.clone(),
            added: false,
        });
    }
    let session_live = !held.is_empty();
    // an automatic window matches a live index, never one this plan adds
    let live_index: BTreeSet<u32> = held.keys().copied().collect();
    // a hand-set name first, each live window once
    let mut taken: BTreeSet<u32> = BTreeSet::new();
    let by_name: Vec<Option<u32>> = saved
        .iter()
        .map(|w| {
            let i = held
                .iter()
                .find(|(i, n)| !w.auto_name && n.name == w.name && !taken.contains(*i))
                .map(|(i, _)| *i)?;
            taken.insert(i);
            Some(i)
        })
        .collect();
    // then a window tmux names by its Claudes: the live windows that run one of them, those not
    // taken, and whether one runs in a window taken already (a pane joined to another window)
    let by_ids: Vec<Option<(Vec<u32>, bool)>> = saved
        .iter()
        .zip(&by_name)
        .map(|(w, name)| {
            (name.is_none() && w.auto_name && !w.ids.is_empty()).then(|| {
                let runs: BTreeSet<u32> = live
                    .iter()
                    .filter(|p| p.session == session)
                    .filter(|p| conversation(p).is_some_and(|s| w.ids.iter().any(|i| i == s)))
                    .map(|p| p.window)
                    .collect();
                let at: Vec<u32> = runs.iter().copied().filter(|i| !taken.contains(i)).collect();
                let elsewhere = at.len() < runs.len();
                if let [index] = at[..] {
                    taken.insert(index);
                }
                (at, elsewhere)
            })
        })
        .collect();
    // a live window where Claude Code runs, with a session id or none (`Runs::Claude`)
    let runs_claude = |index: u32| {
        live.iter()
            .any(|p| p.session == session && p.window == index && matches!(p.runs, crate::data::Runs::Claude(_)))
    };
    let mut fates = Vec::new();
    for (k, w) in saved.iter().enumerate() {
        let fate = match (by_name[k], &by_ids[k]) {
            (Some(index), _) => WindowFate::There { index },
            (None, Some((at, elsewhere))) => match at[..] {
                [index] => WindowFate::There { index },
                // its claudes exited: the live window at its index, when no claude runs there
                [] if !elsewhere && live_index.contains(&w.index) && !taken.contains(&w.index) && !runs_claude(w.index) => {
                    taken.insert(w.index);
                    WindowFate::There { index: w.index }
                }
                [] => add(&mut held, w, !session_live && k == 0)?,
                _ => WindowFate::Split { at: at.clone() },
            },
            (None, None) if w.auto_name && live_index.contains(&w.index) && !taken.contains(&w.index) => {
                taken.insert(w.index);
                WindowFate::There { index: w.index }
            }
            (None, None) => add(&mut held, w, !session_live && k == 0)?,
        };
        fates.push(fate);
    }
    Ok(fates)
}

struct SavedWindow {
    index: u32,
    name: String,
    auto_name: bool,
    layout: String,
    /// The sessions its Claude panes ran ([`claude_ids`]).
    ids: Vec<String>,
    panes: Vec<PanePlan>,
}

/// The session ids the Claude panes of `panes` ran, as the save holds them: only a session id
/// ([`crate::board::is_session_id`]), as the live read keeps no other (#2048), so none could match.
fn claude_ids(panes: &[PanePlan]) -> Vec<String> {
    panes
        .iter()
        .filter_map(|p| match &p.run {
            Run::Claude { id: Some(id), .. } if crate::board::is_session_id(id) => Some(id.clone()),
            _ => None,
        })
        .collect()
}

fn saved_window(session: &str, w: &Value) -> Result<SavedWindow, String> {
    let bad = || format!("a window of session {} in the save is not a saved window", flag_word(session));
    let panes = w["panes"]
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|p| saved_pane(p).ok_or_else(bad))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SavedWindow {
        index: w["index"].as_u64().and_then(|i| u32::try_from(i).ok()).ok_or_else(bad)?,
        name: w["name"].as_str().ok_or_else(bad)?.to_string(),
        auto_name: w["auto_name"].as_bool().ok_or_else(bad)?,
        layout: w["layout"].as_str().ok_or_else(bad)?.to_string(),
        ids: claude_ids(&panes),
        panes,
    })
}

/// A saved pane, its fate `There`: so it stays in a window that is there, and in a window to add
/// [`pane_fate`] decides it.
fn saved_pane(p: &Value) -> Option<PanePlan> {
    let text = |v: &Value| v.as_str().map(String::from);
    let list = |v: &Value| -> Option<Vec<String>> { v.as_array()?.iter().map(text).collect() };
    let run = match &p["run"] {
        Value::Null => Run::Shell,
        r if r.get("claude").is_some() => {
            let c = &r["claude"];
            Run::Claude {
                id: text(&c["session"]),
                config: text(&c["config"]),
                dir: text(&c["dir"]),
                dir_read: false,
                // both are there, and exactly one is not `null`
                flags: match (c.get("args")?, c.get("args_fault")?) {
                    (args, Value::Null) => Ok(list(args)?),
                    (Value::Null, Value::String(why)) => Err(why.clone()),
                    _ => return None,
                },
                left_out: list(&c["left_out"])?,
            }
        }
        r if r.get("ssh").is_some() => Run::Ssh(match &r["ssh"]["argv"] {
            Value::Null => None,
            argv => Some(list(argv)?),
        }),
        _ => return None,
    };
    Some(PanePlan {
        saved_index: u32::try_from(p["index"].as_u64()?).ok()?,
        // #2689: "" names no folder, so it is none saved, as `null` is
        cwd: text(&p["cwd"]).filter(|c| !c.is_empty()),
        role: text(&p["role"])?,
        run,
        fate: PaneFate::There { missing: None },
        home: false,
    })
}

/// `w` added at its saved index when no window holds it, else at the first free one above,
/// naming the window that held it; the index is then held.
fn add(held: &mut BTreeMap<u32, Holder>, w: &SavedWindow, new_session: bool) -> Result<WindowFate, String> {
    let (index, held_by) = match held.get(&w.index) {
        None => (w.index, None),
        Some(by) => {
            let free = (w.index..=u32::MAX)
                .find(|i| !held.contains_key(i))
                .ok_or("no window index is free")?;
            (free, Some(by.clone()))
        }
    };
    held.insert(
        index,
        Holder {
            name: w.name.clone(),
            added: true,
        },
    );
    Ok(WindowFate::Add {
        index,
        held_by,
        new_session,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fake, ID, Tmp, child_log, go, private, shell};
    use super::super::{Fail, SCHEMA, World};
    use super::*;
    use crate::data::Runs;
    use crate::data::accounts::STRIPPED;
    use serde_json::json;

    fn live(s: &str, w: u32, name: &str, auto_name: bool) -> LayoutPane {
        LayoutPane {
            window_name: name.into(),
            auto_name,
            ..shell(s, w, 0, "/a")
        }
    }

    fn win(index: u32, name: &str, auto_name: bool) -> Value {
        json!({ "index": index, "name": name, "auto_name": auto_name, "layout": "lay", "panes": [] })
    }

    fn save(sessions: Value) -> Value {
        json!({ "schema_version": SCHEMA, "sessions": sessions })
    }

    fn fates(save: &Value, live: &[LayoutPane]) -> Vec<(String, u32, WindowFate)> {
        windows(save, live)
            .unwrap()
            .into_iter()
            .map(|w| (w.session, w.saved_index, w.fate))
            .collect()
    }

    /// An added window's fate; `held_by` the holder of its saved index, and whether that holder
    /// is a window of the save rather than a live one.
    fn add(index: u32, held_by: Option<(&str, bool)>, new_session: bool) -> WindowFate {
        WindowFate::Add {
            index,
            held_by: held_by.map(|(name, added)| Holder { name: name.into(), added }),
            new_session,
        }
    }

    #[test]
    fn a_session_not_live_is_added_whole() {
        let s = save(json!([{ "name": "s", "windows": [win(0, "a", false), win(1, "b", true)] }]));
        assert_eq!(
            fates(&s, &[live("t", 0, "x", true)]),
            [("s".into(), 0, add(0, None, true)), ("s".into(), 1, add(1, None, false))]
        );
    }

    #[test]
    fn a_hand_named_window_is_matched_by_name_wherever_it_is() {
        let s = save(json!([{ "name": "s", "windows": [win(3, "api", false)] }]));
        assert_eq!(
            fates(&s, &[live("s", 5, "api", false)]),
            [("s".into(), 3, WindowFate::There { index: 5 })]
        );
    }

    #[test]
    fn a_hand_named_window_whose_index_is_held_goes_to_the_next_free() {
        let s = save(json!([{ "name": "s", "windows": [win(3, "api", false)] }]));
        let l = [live("s", 3, "build", false), live("s", 4, "x", true)];
        assert_eq!(fates(&s, &l), [("s".into(), 3, add(5, Some(("build", false)), false))]);
    }

    #[test]
    fn an_automatic_window_is_matched_by_its_index() {
        let s = save(json!([{ "name": "s", "windows": [win(2, "2.1.318", true)] }]));
        assert_eq!(
            fates(&s, &[live("s", 2, "zsh", true)]),
            [("s".into(), 2, WindowFate::There { index: 2 })]
        );
        assert_eq!(fates(&s, &[live("s", 0, "zsh", true)]), [("s".into(), 2, add(2, None, false))]);
    }

    #[test]
    fn two_hand_windows_of_one_name_match_one_to_one() {
        let s = save(json!([{ "name": "s", "windows": [win(1, "api", false), win(2, "api", false)] }]));
        assert_eq!(
            fates(&s, &[live("s", 7, "api", false)]),
            [
                ("s".into(), 1, WindowFate::There { index: 7 }),
                ("s".into(), 2, add(2, None, false))
            ]
        );
    }

    /// The live `api` at 1 is the saved `api`, by its name; the saved automatic window at 1 is
    /// then not it, so it is added at the next free index.
    #[test]
    fn a_live_window_matched_by_name_is_not_matched_again_by_index() {
        let s = save(json!([{ "name": "s", "windows": [win(0, "api", false), win(1, "zsh", true)] }]));
        assert_eq!(
            fates(&s, &[live("s", 1, "api", false)]),
            [
                ("s".into(), 0, WindowFate::There { index: 1 }),
                ("s".into(), 1, add(2, Some(("api", false)), false))
            ]
        );
    }

    const ID2: &str = "1c2d3e4f-0000-4000-8000-000000000002";
    const ID3: &str = "2d3e4f50-0000-4000-8000-000000000003";

    /// A saved window at `index` that tmux names, a Claude pane for each of `ids`.
    fn ran(index: u32, ids: &[&str]) -> Value {
        let panes: Vec<Value> = (0..)
            .zip(ids)
            .map(|(i, id)| pane_json(i, Some("/a"), "", claude_run(Some(id), None, Some("/a"))))
            .collect();
        json!({ "index": index, "name": "2.1.318", "auto_name": true, "layout": "lay", "panes": panes })
    }

    /// A live pane of session s's window `w` whose claude runs `id`.
    fn runs(w: u32, id: &str) -> LayoutPane {
        LayoutPane {
            runs: Runs::Claude(None),
            claude_session: Some(id.into()),
            ..live("s", w, "2.1.318", true)
        }
    }

    /// #2453: with renumber-windows on, closing window 1 moved window 2 down to 1. The live window
    /// 1 runs saved window 2's claude, so it is that window, and saved window 1 is added.
    #[test]
    fn an_automatic_window_is_matched_by_its_claudes_wherever_it_moved() {
        let s = save(json!([{ "name": "s", "windows": [ran(0, &[ID]), ran(1, &[ID2]), ran(2, &[ID3])] }]));
        assert_eq!(
            fates(&s, &[runs(0, ID), runs(1, ID3)]),
            [
                ("s".into(), 0, WindowFate::There { index: 0 }),
                ("s".into(), 1, add(2, Some(("2.1.318", false)), false)),
                ("s".into(), 2, WindowFate::There { index: 1 })
            ]
        );
    }

    /// #2453: a live window that runs one of a saved window's two claudes is that window. One
    /// named by hand still matches by its name, and one with no claude by its index.
    #[test]
    fn one_claude_of_its_window_is_enough_and_a_window_with_none_matches_by_index() {
        let s = save(json!([{ "name": "s", "windows": [ran(0, &[ID, ID2]), win(1, "zsh", true), win(2, "api", false)] }]));
        let l = [runs(3, ID2), live("s", 1, "zsh", true), live("s", 5, "api", false)];
        assert_eq!(
            fates(&s, &l),
            [
                ("s".into(), 0, WindowFate::There { index: 3 }),
                ("s".into(), 1, WindowFate::There { index: 1 }),
                ("s".into(), 2, WindowFate::There { index: 5 })
            ]
        );
    }

    /// #2453: a saved window whose claude runs nowhere exited in the live window at its index, when
    /// no claude runs there: it is that window, and its pane says the claude is missing. When
    /// another claude runs there, a window that moved down, it is added.
    #[test]
    fn a_window_whose_claude_exited_is_the_one_at_its_index_unless_another_claude_runs_there() {
        let s = save(json!([{ "name": "s", "windows": [ran(1, &[ID])] }]));
        assert_eq!(
            fates(&s, &[live("s", 0, "zsh", true), live("s", 1, "zsh", true)]),
            [("s".into(), 1, WindowFate::There { index: 1 })]
        );
        assert_eq!(
            fates(&s, &[live("s", 0, "zsh", true), runs(1, ID2)]),
            [("s".into(), 1, add(2, Some(("2.1.318", false)), false))]
        );
        // #2859: a claude whose session id its pane holds not, as one just started, runs the
        // conversation its argv resumes: another one's, or none read, is another claude there
        for argv in [Some(&["claude", "--resume", ID2][..]), None] {
            assert_eq!(
                fates(&s, &[live("s", 0, "zsh", true), resuming(1, argv)]),
                [("s".into(), 1, add(2, Some(("2.1.318", false)), false))],
                "{argv:?}"
            );
        }
    }

    /// A live pane of session s's window `w` whose claude runs `argv`, `None` where it cannot be
    /// read, and whose pane holds no session id, as before its SessionStart hook ran.
    fn resuming(w: u32, argv: Option<&[&str]>) -> LayoutPane {
        LayoutPane {
            runs: Runs::Claude(argv.map(|a| a.iter().map(|s| s.to_string()).collect())),
            ..live("s", w, "2.1.318", true)
        }
    }

    /// #2859: a restore made the window and its claude runs with `--resume`, but its hook has not
    /// marked its pane: the live window that runs it is the saved one, wherever it is, and a second
    /// restore does not add it again and resume the conversation twice.
    #[test]
    fn a_claude_its_hook_has_not_marked_runs_the_conversation_its_resume_flag_names() {
        let s = save(json!([{ "name": "s", "windows": [ran(1, &[ID])] }]));
        let argv = ["claude", "--add-dir", "/d", "--resume", ID];
        assert_eq!(
            fates(&s, &[live("s", 1, "zsh", true), resuming(3, Some(&argv[..]))]),
            [("s".into(), 1, WindowFate::There { index: 3 })]
        );
    }

    /// #2859: `--resume=<id>` names it too.
    #[test]
    fn a_claude_its_hook_has_not_marked_runs_the_conversation_its_resume_value_names() {
        let s = save(json!([{ "name": "s", "windows": [ran(1, &[ID])] }]));
        let argv = format!("--resume={ID}");
        assert_eq!(
            fates(&s, &[live("s", 1, "zsh", true), resuming(3, Some(&["claude", argv.as_str()][..]))]),
            [("s".into(), 1, WindowFate::There { index: 3 })]
        );
    }

    /// #2859: once its hook marked the pane, its session id rules and the argv is not read: after a
    /// `/clear` the argv still names the conversation before.
    #[test]
    fn a_claude_its_hook_marked_runs_its_session_not_the_one_its_argv_names() {
        let s = save(json!([{ "name": "s", "windows": [ran(1, &[ID])] }]));
        let cleared = LayoutPane {
            claude_session: Some(ID2.into()),
            ..resuming(3, Some(&["claude", "--resume", ID][..]))
        };
        assert_eq!(
            fates(&s, &[live("s", 1, "zsh", true), cleared]),
            [("s".into(), 1, WindowFate::There { index: 1 })]
        );
    }

    /// #2453, #2048: a saved claude whose id is no session id, as a save edited by hand holds,
    /// has no id to match by: its window matches by its index, though a claude runs there.
    #[test]
    fn a_saved_id_that_is_no_session_id_leaves_its_window_to_the_index() {
        let s = save(json!([{ "name": "s", "windows": [ran(1, &["x"])] }]));
        let claude = LayoutPane {
            runs: Runs::Claude(None),
            ..live("s", 1, "2.1.318", true)
        };
        assert_eq!(fates(&s, &[claude]), [("s".into(), 1, WindowFate::There { index: 1 })]);
    }

    /// #2453: two saved windows' claudes run in one live window, one pane joined to the other's
    /// window. The first saved window is that window. The second's claude runs there too, so it
    /// did not exit: it is added, not the shell at its index.
    #[test]
    fn a_window_whose_claude_runs_in_a_window_matched_already_is_added() {
        let s = save(json!([{ "name": "s", "windows": [ran(0, &[ID]), ran(1, &[ID2])] }]));
        let joined = LayoutPane { pane: 1, ..runs(0, ID2) };
        assert_eq!(
            fates(&s, &[runs(0, ID), joined, live("s", 1, "zsh", true)]),
            [
                ("s".into(), 0, WindowFate::There { index: 0 }),
                ("s".into(), 1, add(2, Some(("zsh", false)), false))
            ]
        );
    }

    /// #2859: a saved window whose two claudes run in two live windows, one marked by its hook and
    /// one found by its argv alone, is split as when both are marked.
    #[test]
    fn a_window_whose_claudes_run_marked_and_unmarked_in_two_windows_is_split() {
        let s = save(json!([{ "name": "s", "windows": [ran(0, &[ID, ID2])] }]));
        let l = [runs(1, ID), resuming(2, Some(&["claude", "--resume", ID2][..]))];
        assert_eq!(fates(&s, &l), [("s".into(), 0, WindowFate::Split { at: vec![1, 2] })]);
    }

    /// #2453: a saved window whose two claudes run in two live windows is neither: it is not made,
    /// and each of its panes says why.
    #[test]
    fn a_window_whose_claudes_run_in_two_windows_is_said_and_not_made() {
        let s = save(json!([{ "name": "s", "windows": [ran(0, &[ID, ID2])] }]));
        let l = [runs(1, ID), runs(2, ID2)];
        assert_eq!(fates(&s, &l), [("s".into(), 0, WindowFate::Split { at: vec![1, 2] })]);
        let (_t, w, _) = rig("split", &[]);
        *w.panes.borrow_mut() = Some(l.to_vec());
        put(&w, json!([{ "name": "s", "windows": [ran(0, &[ID, ID2])] }]));
        let why = "its claudes run in windows 1 and 2 of the session, so which one it is cannot be told";
        assert_eq!(split(&[1, 2, 3]), why.replace("1 and 2", "1, 2 and 3"));
        let p = plan(&w, "latest").unwrap();
        assert!(p.windows[0].panes.iter().all(|pn| pn.fate == PaneFate::Fail(why.into())), "{p:?}");
        assert!(plan_lines(&p).contains(&format!("s:0.1  fail: {why}")), "{}", plan_lines(&p));
    }

    /// Folders `a` and `b`, an account `acct` holding the transcripts of `ids` started in `b`,
    /// and a world whose HOME is the folder.
    fn rig(name: &str, ids: &[&str]) -> (Tmp, Fake, String) {
        let t = Tmp::new(name);
        let root = t.0.display().to_string();
        for d in ["a", "b", "acct"] {
            std::fs::create_dir_all(t.0.join(d)).unwrap();
        }
        for id in ids {
            let f = crate::data::transcript::transcript_in(&t.0.join("acct"), id, &format!("{root}/b")).unwrap();
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "").unwrap();
        }
        let w = Fake::new(&t.0);
        *w.panes.borrow_mut() = Some(Vec::new());
        private(&w);
        (t, w, root)
    }

    fn put(w: &Fake, sessions: Value) {
        std::fs::write(w.dir().join("1795951160000-manual.json"), save(sessions).to_string()).unwrap();
    }

    fn pane_json(index: u32, cwd: Option<&str>, role: &str, run: Value) -> Value {
        json!({ "index": index, "cwd": cwd, "role": role, "run": run })
    }

    fn claude_run(id: Option<&str>, config: Option<&str>, dir: Option<&str>) -> Value {
        json!({ "claude": {
            "session": id, "config": config, "dir": dir, "args": [], "args_fault": null, "left_out": []
        } })
    }

    /// `run` with the flags a restore passes again and the save's notes on what it left out.
    fn with_flags(mut run: Value, args: Value, left_out: Value) -> Value {
        run["claude"]["args"] = args;
        run["claude"]["left_out"] = left_out;
        run
    }

    /// `run` with no flags, for the reason `why`.
    fn with_fault(mut run: Value, why: &str) -> Value {
        run["claude"]["args"] = Value::Null;
        run["claude"]["args_fault"] = json!(why);
        run
    }

    fn one_window(panes: Vec<Value>) -> Value {
        json!([{ "name": "s", "windows": [{ "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": panes }] }])
    }

    #[test]
    fn each_pane_line_names_its_fate() {
        let (_t, w, r) = rig("lines", &[ID, ID2]);
        let acct = format!("{r}/acct");
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        *w.panes.borrow_mut() = Some(vec![
            LayoutPane {
                role: "api".into(),
                ..live("t", 0, "w0", true)
            },
            live("t", 3, "build", false),
            live("u", 1, "w1", true),
            LayoutPane {
                pane: 1,
                ..live("u", 1, "w1", true)
            },
        ]);
        *w.running.borrow_mut() = vec![(ID2.into(), "%7".into())];
        let api = claude_run(Some(ID), Some(&acct), Some(&b));
        let api = with_flags(api, json!(["--add-dir", a]), json!(["bypassPermissions"]));
        put(
            &w,
            json!([
                { "name": "s", "windows": [
                    { "index": 0, "name": "w0", "auto_name": true, "layout": "lay", "panes": [
                        pane_json(0, Some(&a), "", Value::Null),
                        pane_json(1, Some(&b), "api", api) ] },
                    { "index": 2, "name": "w2", "auto_name": true, "layout": "lay", "panes": [
                        pane_json(0, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))) ] },
                    { "index": 4, "name": "w4", "auto_name": true, "layout": "lay", "panes": [
                        pane_json(0, Some(&format!("{r}/c")), "", json!({ "ssh": { "argv": ["ssh", "-p", "2222", "u@h"] } })) ] } ] },
                { "name": "u", "windows": [
                    { "index": 1, "name": "w1", "auto_name": true, "layout": "lay", "panes": [
                        pane_json(0, Some(&a), "", Value::Null),
                        pane_json(1, Some(&b), "", claude_run(Some(ID3), Some(&acct), Some(&b))) ] } ] },
                { "name": "t", "windows": [
                    { "index": 3, "name": "api", "auto_name": false, "layout": "lay", "panes": [
                        pane_json(0, Some(&a), "", Value::Null) ] } ] }
            ]),
        );
        let want = format!(
            "s:0.0  restore: shell in {a}\n\
             s:0.1  restore: claude 0b5e7c1a ({acct}) --add-dir {a} in {b}, without bypassPermissions, role \"api\" held by t:0.0, left off\n\
             s:2.0  already running in %7: claude 1c2d3e4f, a shell in {b}\n\
             s:4.0  fail: folder gone: {r}/c (ssh -p 2222 u@h)\n\
             u:1.0  already there\n\
             u:1.1  already there, no claude 2d3e4f50 in it\n\
             t:3.0  restore: shell in {a}\n\
             s:4    fails: no pane to restore\n\
             t:3    add at 4: index 3 held by \"build\"\n\
             restore 3 of 7 panes, 3 already there or running, 1 fail\n"
        );
        assert_eq!(go(&w, &["plan", "latest"]), Ok(want));
    }

    #[test]
    fn each_failure_names_its_cause() {
        let (_t, w, r) = rig("fails", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        let home_acct = format!("{r}/.claude");
        let rows: Vec<(Value, String)> = vec![
            (
                pane_json(0, Some(&format!("{r}/gone")), "", Value::Null),
                format!("folder gone: {r}/gone (shell)"),
            ),
            (
                pane_json(0, Some(&b), "", claude_run(None, Some(&acct), Some(&b))),
                "no session id saved (claude)".into(),
            ),
            (
                pane_json(0, Some(&b), "", claude_run(Some(ID), None, Some(&b))),
                "account unknown (claude 0b5e7c1a)".into(),
            ),
            (
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&format!("{r}/noacct")), Some(&b))),
                format!("account gone: {r}/noacct (claude 0b5e7c1a ({r}/noacct))"),
            ),
            (
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(""), Some(&b))),
                format!("account gone: {home_acct} (claude 0b5e7c1a (main))"),
            ),
            // #1842: a config dir named `default` or `main` does not look like the empty one
            (
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some("default"), Some(&b))),
                "account gone: default (claude 0b5e7c1a (default))".into(),
            ),
            (
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some("main"), Some(&b))),
                "account gone: main (claude 0b5e7c1a (\"main\"))".into(),
            ),
            (
                pane_json(0, Some(&a), "", claude_run(Some(ID), Some(&acct), Some(&a))),
                format!("no transcript of 0b5e7c1a for {a} (claude 0b5e7c1a ({acct}))"),
            ),
            (
                pane_json(0, Some(&a), "", json!({ "ssh": { "argv": null } })),
                "no ssh command saved (ssh)".into(),
            ),
        ];
        for (pane, why) in rows {
            put(&w, one_window(vec![pane]));
            let lines = go(&w, &["plan", "latest"]).unwrap();
            assert_eq!(lines.lines().next(), Some(format!("s:0.0  fail: {why}").as_str()), "{lines}");
        }
    }

    #[test]
    fn one_conversation_on_two_saved_panes_starts_once() {
        let (_t, w, r) = rig("twice", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let c = || pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b)));
        let mut second = c();
        second["index"] = json!(1);
        put(&w, one_window(vec![c(), second]));
        let lines = go(&w, &["plan", "latest"]).unwrap();
        let mut l = lines.lines();
        assert_eq!(l.next(), Some(format!("s:0.0  restore: claude 0b5e7c1a ({acct}) in {b}").as_str()));
        assert_eq!(
            l.next(),
            Some(format!("s:0.1  already running in s:0.0: claude 0b5e7c1a, a shell in {b}").as_str())
        );
    }

    #[test]
    fn no_server_no_save_and_a_name_not_in_the_folder_are_refused() {
        let (_t, w, _) = rig("refused", &[]);
        let refused = |args: &[&str]| match go(&w, args) {
            Err(Fail::Refused(why)) => why,
            other => format!("{other:?}"),
        };
        assert_eq!(refused(&["plan", "latest"]), "no save yet");
        assert_eq!(refused(&["plan", "1795951160000-manual.json"]), "no save 1795951160000-manual.json");
        put(&w, one_window(vec![]));
        assert_eq!(
            refused(&["plan", "../1795951160000-manual.json"]),
            "no save ../1795951160000-manual.json"
        );
        assert_eq!(refused(&["plan", "x\ny"]), r#"no save "x\ny""#, "#1849: one line");
        *w.up.borrow_mut() = Err("no tmux server running".into());
        assert_eq!(refused(&["plan", "latest"]), "no tmux server running");
    }

    // A classic layout of two panes side by side, 120x40, and a JSON one of a pane, 100x30.
    const LAY0: &str = "bb62,120x40,0,0{60x40,0,0,1,59x40,61,0,2}";
    const LAY2: &str = r#"{"V":2,"L":{"t":"p","w":100,"h":30,"x":0,"y":0,"i":0,"I":"%0"}}"#;

    fn ssh_run() -> Value {
        json!({ "ssh": { "argv": ["ssh", "-p", "2222", "u@h"] } })
    }

    fn writes(w: &Fake) -> Vec<Vec<String>> {
        w.writes.borrow().clone()
    }

    /// #1796: what a restored pane runs to start `words` in `folder`: `/bin/sh` enters the folder
    /// first, with no message.
    fn entered(folder: &str, words: &str) -> String {
        let guard = r#"'cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"'"#;
        format!("exec /bin/sh -c {guard} sh {} '' {words}", crate::msg::sh_quote(folder))
    }

    /// #2612: the empty folder a restored claude reads Anthropic profiles from, under the fake's
    /// home, as the restore makes it
    fn none_of(w: &Fake) -> String {
        w.home.join(".local/state/tmux-cockpit/anthropic-none").display().to_string()
    }

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_restore_runs_these_steps_in_order() {
        let (_t, w, r) = rig("steps", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 0, "name": "api", "auto_name": false, "layout": LAY0, "panes": [
                    pane_json(0, Some(&b), "api", claude_run(Some(ID), Some(&acct), Some(&b))),
                    pane_json(1, Some(&a), "", Value::Null) ] },
                { "index": 2, "name": "w2", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&a), "", ssh_run()) ] } ] }]),
        );
        // the program `accounts start` runs too: COCKPIT_CLAUDE when set
        *w.claude.borrow_mut() = "/o p/claude".into();
        let resume = entered(
            &b,
            &format!(
                "env {STRIPPED} 'CLAUDE_CONFIG_DIR={acct}' 'ANTHROPIC_CONFIG_DIR={}' '/o p/claude' --resume '{ID}'",
                none_of(&w)
            ),
        );
        let first = [
            "new-session",
            "-d",
            "-s",
            "s",
            "-n",
            "api",
            "-c",
            &b,
            "-x",
            "120",
            "-y",
            "40",
            &resume,
        ];
        let want = vec![
            argv(&first),
            argv(&["split-window", "-d", "-t", "%1", "-c", &a]),
            argv(&["select-layout", "-t", "@1", "tiled"]),
            argv(&["select-layout", "-t", "@1", LAY0]),
            argv(&["set", "-p", "-t", "%1", "@cockpit_role", "api"]),
            argv(&["new-window", "-d", "-t", "=s:2", "-c", &a, &entered(&a, "'ssh' '-p' '2222' 'u@h'")]),
            argv(&["select-layout", "-t", "@6", LAY2]),
        ];
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(writes(&w), want);
        assert_eq!(
            report,
            format!(
                "s:0.0  restored: claude 0b5e7c1a ({acct}) in {b}\n\
                 s:0.1  restored: shell in {a}\n\
                 s:2.0  restored: ssh -p 2222 u@h in {a}\n\
                 restored 3 of 3 panes, 0 already there or running, 0 failed\n"
            )
        );
        assert_eq!(code, 0);
    }

    /// A JSON layout gives the new session its size too, and a first window that tmux makes at
    /// another index (base-index 1) is moved to the saved one.
    #[test]
    fn a_first_window_off_its_index_is_moved_there() {
        let (_t, w, r) = rig("moved", &[]);
        w.base_index.set(1);
        let a = format!("{r}/a");
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        let (_, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            writes(&w),
            [
                argv(&["new-session", "-d", "-s", "s", "-c", &a, "-x", "100", "-y", "30"]),
                argv(&["move-window", "-s", "@1", "-t", "=s:0"]),
                argv(&["select-layout", "-t", "@1", LAY2]),
            ]
        );
        assert_eq!(code, 0);
    }

    /// `-t s` would match a session `s2` by its prefix: every target of `s` is `=s:`.
    #[test]
    fn session_targets_are_exact() {
        let (_t, w, r) = rig("exact", &[]);
        let a = format!("{r}/a");
        *w.panes.borrow_mut() = Some(vec![live("s2", 0, "w0", true)]);
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 0, "name": "w0", "auto_name": true, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] },
            { "index": 1, "name": "w1", "auto_name": true, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        restore(&w, "latest").unwrap();
        let ws = writes(&w);
        assert_eq!(ws[0][..4], argv(&["new-session", "-d", "-s", "s"]));
        for t in ws.iter().flat_map(|a| a.windows(2).filter(|p| p[0] == "-t").map(|p| p[1].clone())) {
            assert!(t.starts_with("=s:") || t.starts_with('@') || t.starts_with('%'), "{t}");
        }
        assert!(ws.iter().any(|a| a.contains(&"=s:1".to_string())), "{ws:?}");
    }

    #[test]
    fn a_folder_with_a_hash_is_escaped() {
        let (t, w, r) = rig("hash", &[]);
        std::fs::create_dir_all(t.0.join("a#b")).unwrap();
        put(&w, one_window(vec![pane_json(0, Some(&format!("{r}/a#b")), "", Value::Null)]));
        restore(&w, "latest").unwrap();
        let ws = writes(&w);
        let c = ws[0].iter().position(|x| x == "-c").unwrap();
        assert_eq!(ws[0][c + 1], format!("{r}/a##b"));
    }

    /// A save of the wrong shape is refused whole: `layout save` never writes one, and
    /// `read_save` checks only its schema.
    #[test]
    fn a_save_of_the_wrong_shape_is_refused() {
        let pane = |run: Value| json!({ "index": 0, "cwd": "/a", "role": "", "run": run });
        let window = |panes: Value| json!({ "index": 0, "name": "w", "auto_name": true, "layout": "l", "panes": panes });
        let running = |run: Value| save(json!([{ "name": "s", "windows": [window(json!([pane(run)]))] }]));
        let claude = |args: Value, fault: Value, left_out: Value| {
            running(json!({ "claude": { "args": args, "args_fault": fault, "left_out": left_out } }))
        };
        let not_a_window = Err("a window of session s in the save is not a saved window".to_string());
        let rows: Vec<(Value, Result<(), String>)> = vec![
            (
                json!({ "schema_version": SCHEMA, "sessions": 5 }),
                Err("the save holds no sessions".into()),
            ),
            (save(json!([{ "windows": [] }])), Err("a session of the save has no name".into())),
            (
                save(json!([{ "name": "s", "windows": 3 }])),
                Err("session s of the save holds no windows".into()),
            ),
            // #1841: a refusal stays one line
            (
                save(json!([{ "name": "s\nt", "windows": 3 }])),
                Err(r#"session "s\nt" of the save holds no windows"#.into()),
            ),
            (
                save(json!([{ "name": "s\nt", "windows": [{ "index": 0, "name": "w" }] }])),
                Err(r#"a window of session "s\nt" in the save is not a saved window"#.into()),
            ),
            (
                save(json!([{ "name": "s", "windows": [{ "index": 0, "name": "w" }] }])),
                not_a_window.clone(),
            ),
            // a program the save does not restore is not read as a shell
            (
                save(json!([{ "name": "s", "windows": [window(json!([pane(json!({ "mosh": {} }))]))] }])),
                not_a_window.clone(),
            ),
            (
                save(json!([{ "name": "s", "windows": [window(json!([pane(json!({ "ssh": { "argv": [1] } }))]))] }])),
                not_a_window.clone(),
            ),
            // flags or notes that are no lists of words are not read as none
            (claude(json!([1]), Value::Null, json!([])), not_a_window.clone()),
            (claude(json!([]), Value::Null, Value::Null), not_a_window.clone()),
            // the flags, or why there are none: not both, neither, or a reason that is no text
            (claude(json!([]), json!("why"), json!([])), not_a_window.clone()),
            (claude(Value::Null, Value::Null, json!([])), not_a_window.clone()),
            (claude(Value::Null, json!(1), json!([])), not_a_window.clone()),
            // and neither key may be missing
            (running(json!({ "claude": { "args": [], "left_out": [] } })), not_a_window.clone()),
            (running(json!({ "claude": { "args_fault": "why", "left_out": [] } })), not_a_window),
            (claude(json!([]), Value::Null, json!([])), Ok(())),
            (claude(Value::Null, json!("why"), json!([])), Ok(())),
            (
                save(json!([{ "name": "s", "windows": [window(json!([pane(Value::Null)]))] }])),
                Ok(()),
            ),
        ];
        for (v, want) in rows {
            assert_eq!(windows(&v, &[]).map(drop), want, "{v}");
        }
    }

    /// An index held by a window of the save, not a live one, is said so in the plan and the
    /// report.
    #[test]
    fn a_window_held_by_one_of_this_save_says_so() {
        let (_t, w, r) = rig("heldadd", &[]);
        let a = format!("{r}/a");
        *w.panes.borrow_mut() = Some(vec![live("s", 3, "build", false)]);
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 3, "name": "api", "auto_name": false, "layout": LAY2, "panes": [pane_json(0, Some(&a), "", Value::Null)] },
                { "index": 4, "name": "zsh", "auto_name": true, "layout": LAY2, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        let lines = go(&w, &["plan", "latest"]).unwrap();
        assert!(lines.contains("s:3    add at 4: index 3 held by \"build\"\n"), "{lines}");
        assert!(
            lines.contains("s:4    add at 5: index 4 held by \"api\", a window of this save\n"),
            "{lines}"
        );
        let (report, _) = restore(&w, "latest").unwrap();
        assert!(report.contains("s:3    added at 4: index 3 held by \"build\"\n"), "{report}");
        assert!(
            report.contains("s:4    added at 5: index 4 held by \"api\", a window of this save\n"),
            "{report}"
        );
    }

    /// A saved session with one shell pane in `cwd`.
    fn session_json(name: &str, cwd: &str) -> Value {
        json!({ "name": name, "windows": [
            { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [pane_json(0, Some(cwd), "", Value::Null)] } ] })
    }

    /// A server `exit-empty off` keeps up with no session has no pane (#1957): a restore plans
    /// against none, as `layout plan` does (#1893), though tmux refuses the live read there, and
    /// makes every saved pane. Its first write is new-session's: there is no window to add to.
    #[test]
    fn with_no_session_a_restore_makes_every_pane_from_new_session() {
        let (_t, w, r) = rig("nosession", &[]);
        put(&w, json!([session_json("s", &format!("{r}/a"))]));
        // list-panes -a answers "no current target" there
        *w.up.borrow_mut() = Ok(false);
        *w.panes.borrow_mut() = None;
        let (report, code) = restore(&w, "latest").unwrap();
        let made: Vec<String> = writes(&w).iter().map(|a| a[0].clone()).collect();
        assert_eq!(made.first().map(String::as_str), Some("new-session"), "{made:?}");
        assert!(!made.iter().any(|m| m == "new-window"), "{made:?}");
        assert_eq!(
            (report.lines().last(), code),
            (Some("restored 1 of 1 panes, 0 already there or running, 0 failed"), 0)
        );
    }

    /// With `$COCKPIT_ACTION` set, a restore writes `switch $<id>` there, the line `tm` reads
    /// from the sessions picker: the save's first session, in the save's order, that the server
    /// has after the restore. A session none of whose panes is made is passed over.
    #[test]
    fn a_restore_names_the_saves_first_session_to_attach_to() {
        let (_t, w, r) = rig("attach", &[]);
        let act = format!("{r}/act");
        *w.action.borrow_mut() = Some(act.clone());
        *w.panes.borrow_mut() = Some(vec![live("x", 0, "w0", true)]);
        let (a, gone) = (format!("{r}/a"), format!("{r}/gone"));
        put(
            &w,
            json!([session_json("g", &gone), session_json("s#1", &a), session_json("x", &a)]),
        );
        let (report, _) = restore(&w, "latest").unwrap();
        assert_eq!(std::fs::read_to_string(&act).unwrap(), "switch $1\n");
        assert!(
            report.ends_with(
                "restored 1 of 3 panes, 1 already there or running, 1 failed\n\
                 the save's first session \"g\" is not there: the session to attach to is \"s#1\"\n"
            ),
            "{report}"
        );
    }

    /// #2746: a listing of sessions tmux cut is read again, and the session made is passed on;
    /// one cut at each of the three reads passes nothing on, in the cut's words.
    #[test]
    fn a_cut_listing_of_sessions_is_read_again_and_passed_on() {
        let (_t, w, r) = rig("attachcut", &[]);
        let act = format!("{r}/act");
        *w.action.borrow_mut() = Some(act.clone());
        *w.panes.borrow_mut() = Some(vec![live("x", 0, "w0", true)]);
        put(&w, json!([session_json("s", &format!("{r}/a"))]));
        w.sessions_cut.set(1);
        let (report, _) = restore(&w, "latest").unwrap();
        assert_eq!(std::fs::read_to_string(&act).ok().as_deref(), Some("switch $1\n"), "{report}");
        std::fs::remove_file(&act).unwrap();
        w.sessions_cut.set(3);
        let (report, _) = restore(&w, "latest").unwrap();
        let want = "the session to attach to was not passed on: tmux cut the session listing three times\n";
        assert!(report.ends_with(want), "{report}");
        assert!(!std::path::Path::new(&act).exists());
        let want = [
            "tmux cut session listing -, try 1 of 3",
            "tmux cut session listing -, try 2 of 3",
            "tmux cut the session listing - three times",
        ];
        assert_eq!(child_log("layout::restore::tests::restore_log_child", "sessions"), want);
    }

    /// #2699: the child half of the rows that cut a restore's listings, through [`child_log`]. With
    /// `LAYOUT_LOG_CHILD` `sessions`, a restore whose listing of sessions tmux cut at each of its
    /// three reads; with `panes`, one whose listing of panes after new-session tmux cut so; else
    /// it returns. COCKPIT_LOG is process-wide, so the restore logs in a process of its own.
    #[test]
    fn restore_log_child() {
        let Ok(which) = std::env::var("LAYOUT_LOG_CHILD") else { return };
        let (_t, w, r) = rig("restorelog", &[]);
        let a = format!("{r}/a");
        match which.as_str() {
            "sessions" => {
                *w.action.borrow_mut() = Some(format!("{r}/act"));
                *w.panes.borrow_mut() = Some(vec![live("x", 0, "w0", true)]);
                put(&w, json!([session_json("s", &a)]));
                w.sessions_cut.set(3);
            }
            "panes" => {
                w.cut_lists.borrow_mut().extend([0, 1, 2]);
                put(
                    &w,
                    one_window(vec![
                        pane_json(0, Some(&a), "", Value::Null),
                        pane_json(1, Some(&a), "", Value::Null),
                    ]),
                );
            }
            _ => return,
        }
        restore(&w, "latest").unwrap();
    }

    /// The first session of the save may be one that was there already.
    #[test]
    fn a_session_already_there_is_the_one_to_attach_to() {
        let (_t, w, r) = rig("attachlive", &[]);
        let act = format!("{r}/act");
        *w.action.borrow_mut() = Some(act.clone());
        *w.panes.borrow_mut() = Some(vec![live("x", 0, "w0", true)]);
        let a = format!("{r}/a");
        put(&w, json!([session_json("x", &a), session_json("s", &a)]));
        let (report, _) = restore(&w, "latest").unwrap();
        assert_eq!(std::fs::read_to_string(&act).unwrap(), "switch $0\n");
        assert!(report.ends_with(" failed\n"), "the save's first session needs no line: {report}");
    }

    /// A restore that leaves the server none of the save's sessions names none, and `tm` says so.
    #[test]
    fn a_restore_with_no_session_of_the_save_names_none() {
        let (_t, w, r) = rig("attachnone", &[]);
        let act = format!("{r}/act");
        *w.action.borrow_mut() = Some(act.clone());
        *w.panes.borrow_mut() = Some(vec![live("x", 0, "w0", true)]);
        put(&w, json!([session_json("g", &format!("{r}/gone"))]));
        let (_, code) = restore(&w, "latest").unwrap();
        assert_eq!(code, 4);
        assert!(!std::path::Path::new(&act).exists());
    }

    /// An empty `$COCKPIT_ACTION` is no file, as for every other reader of it.
    #[test]
    fn an_empty_cockpit_action_names_nothing() {
        let (_t, w, r) = rig("attachempty", &[]);
        *w.action.borrow_mut() = Some(String::new());
        *w.panes.borrow_mut() = Some(vec![live("x", 0, "w0", true)]);
        put(&w, json!([session_json("s", &format!("{r}/a"))]));
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.lines().last(), code),
            (Some("restored 1 of 1 panes, 0 already there or running, 0 failed"), 0)
        );
    }

    /// The session not passed on is a line of the report, with why.
    #[test]
    fn a_session_that_cannot_be_passed_on_says_why() {
        let (_t, w, r) = rig("attachfail", &[]);
        let act = format!("{r}/act");
        *w.action.borrow_mut() = Some(act.clone());
        *w.panes.borrow_mut() = Some(vec![live("x", 0, "w0", true)]);
        let a = format!("{r}/a");
        put(&w, json!([session_json("s", &a)]));
        // a file there already: the action is written fresh or not at all
        std::fs::write(&act, "").unwrap();
        let (report, _) = restore(&w, "latest").unwrap();
        assert!(
            report.ends_with(&format!(
                "the session to attach to was not passed on: cannot write {act}: File exists (os error 17)\n"
            )),
            "{report}"
        );
        std::fs::remove_file(&act).unwrap();
        // #1841: tmux's words go into the report as one line
        for (said, shown) in [
            ("no server running on /tmp/fake", "no server running on /tmp/fake"),
            ("bad\nsession", "bad\\nsession"),
        ] {
            *w.sessions_unread.borrow_mut() = Some(said.into());
            let (report, _) = restore(&w, "latest").unwrap();
            let want = format!("the session to attach to was not passed on: tmux did not list its sessions: {shown}\n");
            assert!(report.ends_with(&want), "{report}");
            assert!(!std::path::Path::new(&act).exists());
        }
        // the path goes into the report as one line
        *w.sessions_unread.borrow_mut() = None;
        let odd = format!("{r}/a\nb");
        std::fs::write(&odd, "").unwrap();
        *w.action.borrow_mut() = Some(odd);
        let (report, _) = restore(&w, "latest").unwrap();
        assert!(
            report.ends_with(&format!(
                "the session to attach to was not passed on: cannot write {r}/ab: File exists (os error 17)\n"
            )),
            "{report}"
        );
    }

    /// The progress total counts the Claude panes the restore starts: one whose window tmux
    /// refuses before it is reached is taken off it, and the first, started before, stays.
    #[test]
    fn the_progress_total_counts_only_the_claudes_started() {
        let (_t, w, r) = rig("total", &[ID, ID2, ID3]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        *w.panes.borrow_mut() = Some(vec![live("s", 9, "x", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:0".into(), "create window failed: index 0 in use".into()));
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID3), Some(&acct), Some(&b))),
                    pane_json(1, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] },
                { "index": 1, "name": "w1", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))) ] } ] }]),
        );
        restore(&w, "latest").unwrap();
        assert_eq!(
            *w.progress.borrow(),
            ["starting Claude 1 of 3: s:0.0", "starting Claude 2 of 2: s:1.0"]
        );
    }

    /// A Claude pane that cannot be split into a window the listing after it could not find
    /// (#2746) is taken off the progress total.
    #[test]
    fn a_claude_with_no_window_to_split_into_comes_off_the_total() {
        let (_t, w, r) = rig("noidstotal", &[ID, ID2]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        // the listing after new-session, cut at each of its three reads
        w.cut_lists.borrow_mut().extend([0, 1, 2]);
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&a), "", Value::Null),
                    pane_json(1, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] },
                { "index": 1, "name": "w1", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))) ] } ] }]),
        );
        restore(&w, "latest").unwrap();
        assert_eq!(*w.progress.borrow(), ["starting Claude 1 of 1: s:1.0"]);
    }

    #[test]
    fn a_failed_new_window_fails_its_panes_and_the_rest_go_on() {
        let (_t, w, r) = rig("newwin", &[]);
        let a = format!("{r}/a");
        *w.panes.borrow_mut() = Some(vec![live("s", 5, "x", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:1".into(), "create window failed: index 1 in use".into()));
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 1, "name": "w1", "auto_name": true, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] },
            { "index": 2, "name": "w2", "auto_name": true, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            report,
            format!(
                "s:1.0  failed: tmux: create window failed: index 1 in use (shell)\n\
                 s:2.0  restored: shell in {a}\n\
                 s:1    failed: no pane restored\n\
                 restored 1 of 2 panes, 0 already there or running, 1 failed\n"
            )
        );
        // the second window's steps ran: its "restored" is not the plan's
        assert!(
            writes(&w).iter().any(|a| a[..4] == argv(&["new-window", "-d", "-t", "=s:2"])),
            "{:?}",
            writes(&w)
        );
        // the read after the refusal gives the same index: nothing new, so no second try (#2431)
        assert_eq!(new_windows(&w), ["=s:1", "=s:2"]);
        assert_eq!(code, 3);
    }

    /// The targets of a restore's `new-window` writes, in order.
    fn new_windows(w: &Fake) -> Vec<String> {
        writes(w)
            .into_iter()
            .filter(|a| a[0] == "new-window")
            .map(|a| a[3].clone())
            .collect()
    }

    /// #2431: tmux refuses a `new-window` at the planned index, as another client
    /// (tmux-continuum) made a window there during the restore. The server is read again, and
    /// the saved window, which tmux names, matches the window at its index.
    #[test]
    fn a_window_made_at_its_index_during_the_restore_is_matched_again() {
        let (_t, w, r) = rig("newwinthere", &[]);
        let a = format!("{r}/a");
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "x", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:1".into(), "create window failed: index 1 in use".into()));
        w.panes_after.borrow_mut().push((
            "new-window -d -t =s:1".into(),
            vec![live("s", 0, "x", true), live("s", 1, "bash", true)],
        ));
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 1, "name": "w1", "auto_name": true, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.as_str(), code),
            (
                "s:1.0  already there\nrestored 0 of 1 panes, 1 already there or running, 0 failed\n",
                0
            )
        );
        assert_eq!(new_windows(&w), ["=s:1"]);
    }

    /// #2453: the read after a refused `new-window` matches a window tmux names by its Claude too.
    /// Another client makes a shell at 1 and the saved window's claude runs at 2, so the saved
    /// window is the one at 2, not the shell at its index.
    #[test]
    fn a_window_matched_again_after_a_refusal_is_matched_by_its_claude() {
        let (_t, w, r) = rig("newwinclaude", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "x", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:1".into(), "create window failed: index 1 in use".into()));
        let theirs = LayoutPane {
            claude_session: Some(ID.into()),
            ..live("s", 2, "2.1.318", true)
        };
        w.panes_after.borrow_mut().push((
            "new-window -d -t =s:1".into(),
            vec![live("s", 0, "x", true), live("s", 1, "bash", true), theirs],
        ));
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 1, "name": "w1", "auto_name": true, "layout": LAY0, "panes": [
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.as_str(), code),
            (
                "s:1.0  already there\nrestored 0 of 1 panes, 1 already there or running, 0 failed\n",
                0
            )
        );
        assert_eq!(new_windows(&w), ["=s:1"]);
    }

    /// #2453: after a refused `new-window`, the read finds the saved window's two claudes in two
    /// live windows. Which one it is cannot be told, so its panes fail as the plan's would, and the
    /// restore makes nothing and says so, never a restored count with exit 0.
    #[test]
    fn a_window_whose_claudes_run_in_two_windows_after_a_refusal_fails_its_panes() {
        let (_t, w, r) = rig("newwinsplit", &[ID, ID2]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "x", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:1".into(), "create window failed: index 1 in use".into()));
        w.panes_after.borrow_mut().push((
            "new-window -d -t =s:1".into(),
            vec![live("s", 0, "x", true), runs(1, ID), runs(2, ID2)],
        ));
        let pane = |i: u32, id: &str| pane_json(i, Some(&b), "", claude_run(Some(id), Some(&acct), Some(&b)));
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 1, "name": "w1", "auto_name": true, "layout": LAY2, "panes": [pane(0, ID), pane(1, ID2)] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        let why = "failed: its claudes run in windows 1 and 2 of the session, so which one it is cannot be told";
        assert_eq!(
            (code, report.matches(why).count(), report.lines().last()),
            (4, 2, Some("restored 0 of 2 panes, 0 already there or running, 2 failed")),
            "{report}"
        );
        assert_eq!(new_windows(&w), ["=s:1"]);
    }

    /// #2431: the read after a refused `new-window` is matched with the windows this restore
    /// made. Two saved windows are named `api` by hand: the first is made at 1, and another
    /// client makes an `api` at 2 before the second's `new-window`. The first claims the window
    /// it made, so the second matches the one at 2, where its Claude runs.
    #[test]
    fn a_window_this_restore_made_is_not_matched_again() {
        let (_t, w, r) = rig("newwinours", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "x", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:2".into(), "create window failed: index 2 in use".into()));
        let theirs = LayoutPane {
            claude_session: Some(ID.into()),
            ..live("s", 2, "api", false)
        };
        w.panes_after.borrow_mut().push((
            "new-window -d -t =s:2".into(),
            vec![live("s", 0, "x", true), live("s", 1, "api", false), theirs],
        ));
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 1, "name": "api", "auto_name": false, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] },
                { "index": 2, "name": "api", "auto_name": false, "layout": LAY0, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report, code),
            (
                format!(
                    "s:1.0  restored: shell in {a}\n\
                     s:2.0  already there\n\
                     restored 1 of 2 panes, 1 already there or running, 0 failed\n"
                ),
                0
            )
        );
        assert_eq!(new_windows(&w), ["=s:1", "=s:2"]);
    }

    /// #2431: a window this restore made enters the match at the index it was made at, not its
    /// saved one. `api` is made at 2, as `y` holds 1, so the automatic window saved at 2 is made
    /// at 3, and the one saved at 3 is planned at 4, where another client makes a window first.
    /// The window at 3 is the restore's own, so the one saved at 3 goes to the first free index.
    #[test]
    fn a_made_window_enters_the_match_at_the_index_it_was_made_at() {
        let (_t, w, r) = rig("newwinmoved", &[]);
        let a = format!("{r}/a");
        *w.panes.borrow_mut() = Some(vec![live("s", 1, "y", false)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:4".into(), "create window failed: index 4 in use".into()));
        w.panes_after.borrow_mut().push((
            "new-window -d -t =s:4".into(),
            vec![
                live("s", 1, "y", false),
                live("s", 2, "api", false),
                live("s", 3, "bash", true),
                live("s", 4, "zsh", true),
            ],
        ));
        let shell_in = |index: u32, name: &str, auto_name: bool| json!({ "index": index, "name": name, "auto_name": auto_name, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] });
        put(
            &w,
            json!([{ "name": "s", "windows": [shell_in(1, "api", false), shell_in(2, "w2", true), shell_in(3, "w3", true)] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report, code),
            (
                format!(
                    "s:1.0  restored: shell in {a}\n\
                     s:2.0  restored: shell in {a}\n\
                     s:3.0  restored: shell in {a}\n\
                     s:1    added at 2: index 1 held by \"y\"\n\
                     s:2    added at 3: index 2 held by \"api\", a window of this save\n\
                     s:3    added at 5: index 3 held by \"bash\"\n\
                     restored 3 of 3 panes, 0 already there or running, 0 failed\n"
                ),
                0
            )
        );
        assert_eq!(new_windows(&w), ["=s:2", "=s:3", "=s:4", "=s:5"]);
    }

    /// #2431: a window is tried again once. Each read after a refusal shows a window at the
    /// index the restore wanted, as when another client keeps taking indexes as fast as the
    /// restore reads them: the second refusal fails the window with tmux's words.
    #[test]
    fn a_window_refused_twice_fails_with_the_second_refusal() {
        let (_t, w, r) = rig("newwintwice", &[]);
        let a = format!("{r}/a");
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "x", true)]);
        for i in 1..=3 {
            w.fail_on.borrow_mut().push((
                format!("new-window -d -t =s:{i}"),
                format!("create window failed: index {i} in use"),
            ));
        }
        w.panes_after.borrow_mut().extend([
            (
                "new-window -d -t =s:1".to_string(),
                vec![live("s", 0, "x", true), live("s", 1, "bash", true)],
            ),
            (
                "new-window -d -t =s:2".to_string(),
                vec![live("s", 0, "x", true), live("s", 1, "bash", true), live("s", 2, "zsh", true)],
            ),
        ]);
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 1, "name": "api", "auto_name": false, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.as_str(), code),
            (
                "s:1.0  failed: tmux: create window failed: index 2 in use (shell)\n\
                 s:1    failed: no pane restored\n\
                 restored 0 of 1 panes, 0 already there or running, 1 failed\n",
                4
            )
        );
        assert_eq!(new_windows(&w), ["=s:1", "=s:2"]);
    }

    /// #2431, proof for rematch's arms: a window that was there before the refused one enters
    /// the match at its live index. `api` is there at 1, so the second `api` is planned at 2,
    /// where another client makes an `api` that runs its Claude first. The window at 1 keeps its
    /// own live window, so the second matches the one at 2.
    #[test]
    fn a_window_that_was_there_keeps_its_live_window_in_the_match() {
        let (_t, w, r) = rig("newwinkept", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        *w.panes.borrow_mut() = Some(vec![live("s", 1, "api", false)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:2".into(), "create window failed: index 2 in use".into()));
        let theirs = LayoutPane {
            claude_session: Some(ID.into()),
            ..live("s", 2, "api", false)
        };
        w.panes_after
            .borrow_mut()
            .push(("new-window -d -t =s:2".into(), vec![live("s", 1, "api", false), theirs]));
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 1, "name": "api", "auto_name": false, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] },
                { "index": 2, "name": "api", "auto_name": false, "layout": LAY0, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.as_str(), code),
            (
                "s:1.0  already there\n\
                 s:2.0  already there\n\
                 restored 0 of 2 panes, 2 already there or running, 0 failed\n",
                0
            )
        );
        assert_eq!(new_windows(&w), ["=s:2"]);
    }

    /// #2431, proof for rematch's arms: a window before the refused one with no pane made stays
    /// out of the match. The first `api` fails, as it saved no session id, so no window of it is
    /// made. The second is planned at 2, where another client makes an `api` first: the second
    /// matches it.
    #[test]
    fn a_window_with_no_pane_made_stays_out_of_the_match() {
        let (_t, w, r) = rig("newwinout", &[]);
        let (a, acct) = (format!("{r}/a"), format!("{r}/acct"));
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "x", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-window -d -t =s:2".into(), "create window failed: index 2 in use".into()));
        w.panes_after.borrow_mut().push((
            "new-window -d -t =s:2".into(),
            vec![live("s", 0, "x", true), live("s", 2, "api", false)],
        ));
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 1, "name": "api", "auto_name": false, "layout": LAY0, "panes": [
                    pane_json(0, Some(&a), "", claude_run(None, Some(&acct), Some(&a))) ] },
                { "index": 2, "name": "api", "auto_name": false, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(report.lines().nth(1), Some("s:2.0  already there"), "{report}");
        assert_eq!(new_windows(&w), ["=s:2"]);
        // the first window's pane failed, and none was restored
        assert_eq!(code, 4);
    }

    /// tmux reads `-s` and `-n` as formats, as it does `-c`: `#Sales` would come back as `ales`,
    /// and `#(…)` would run. A target names the session as it is, `#` and all.
    #[test]
    fn a_name_tmux_would_read_as_a_format_is_escaped() {
        let (_t, w, r) = rig("fmtname", &[]);
        let a = format!("{r}/a");
        put(
            &w,
            json!([{ "name": "s#1", "windows": [
            { "index": 0, "name": "#Sales", "auto_name": false, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] },
            { "index": 1, "name": "#(x)", "auto_name": false, "layout": LAY0, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        restore(&w, "latest").unwrap();
        let ws = writes(&w);
        assert_eq!(ws[0][..6], argv(&["new-session", "-d", "-s", "s##1", "-n", "##Sales"]));
        assert_eq!(ws[2][..6], argv(&["new-window", "-d", "-t", "=s#1:1", "-n", "##(x)"]));
    }

    /// A step after its window is made that fails is a note of that window, with tmux's words;
    /// its panes are made.
    #[test]
    fn a_step_after_its_window_is_made_fails_into_a_note() {
        let (_t, w, r) = rig("notes", &[]);
        w.base_index.set(1);
        let a = format!("{r}/a");
        for step in ["move-window", "select-layout", "set -p"] {
            w.fail_on.borrow_mut().push((step.into(), format!("{step} refused")));
        }
        put(&w, one_window(vec![pane_json(0, Some(&a), "api", Value::Null)]));
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            report,
            format!(
                "s:0.0  restored: shell in {a}\n\
                 s:0    left at 1: tmux: move-window refused\n\
                 s:0    layout not applied: tmux: select-layout refused\n\
                 s:0    role \"api\" not set on %1: tmux: set -p refused\n\
                 restored 1 of 1 panes, 0 already there or running, 0 failed\n"
            )
        );
        assert_eq!(code, 0);
    }

    /// #2695: a layout tmux does not answer may still be applied: the note says that, not that it
    /// was not applied.
    #[test]
    fn a_layout_tmux_does_not_answer_is_a_note_that_it_may_still_land() {
        let (_t, w, r) = rig("latelayout", &[]);
        let a = format!("{r}/a");
        w.late_on.borrow_mut().push("select-layout".into());
        put(&w, one_window(vec![pane_json(0, Some(&a), "", Value::Null)]));
        let (report, _) = restore(&w, "latest").unwrap();
        let note = "s:0    tmux did not answer select-layout in 2 s; it may still do it\n";
        assert!(report.contains(note), "{report}");
    }

    /// #2695: a move-window tmux does not answer may still move the window: the note says that,
    /// not where the window was left.
    #[test]
    fn a_move_tmux_does_not_answer_is_a_note_that_it_may_still_land() {
        let (_t, w, r) = rig("latemove", &[]);
        w.base_index.set(1);
        let a = format!("{r}/a");
        w.late_on.borrow_mut().push("move-window".into());
        put(&w, one_window(vec![pane_json(0, Some(&a), "", Value::Null)]));
        let (report, _) = restore(&w, "latest").unwrap();
        let note = "s:0    tmux did not answer move-window in 2 s; it may still do it\n";
        assert!(report.contains(note), "{report}");
    }

    /// #2695: a tiled layout tmux does not answer after a split may still be applied: the note
    /// says that, not that the window was not rebalanced.
    #[test]
    fn a_tiled_layout_tmux_does_not_answer_is_a_note_that_it_may_still_land() {
        let (_t, w, r) = rig("latetiled", &[]);
        let a = format!("{r}/a");
        w.late_on.borrow_mut().push("select-layout -t @1 tiled".into());
        put(&w, one_window((0..2).map(|k| pane_json(k, Some(&a), "", Value::Null)).collect()));
        let (report, _) = restore(&w, "latest").unwrap();
        let note = "s:0    tmux did not answer select-layout in 2 s; it may still do it\n";
        assert!(report.contains(note) && !report.contains("not rebalanced"), "{report}");
    }

    /// #2695: a role tmux does not answer may still be set: the note says that, not that the role
    /// was not set.
    #[test]
    fn a_role_tmux_does_not_answer_is_a_note_that_it_may_still_land() {
        let (_t, w, r) = rig("laterole", &[]);
        let a = format!("{r}/a");
        w.late_on.borrow_mut().push("set -p".into());
        put(&w, one_window(vec![pane_json(0, Some(&a), "api", Value::Null)]));
        let (report, _) = restore(&w, "latest").unwrap();
        let note = "s:0    role \"api\" on %1: tmux did not answer set in 2 s; it may still do it\n";
        assert!(report.contains(note), "{report}");
    }

    /// #2695: a `new-session` tmux does not answer may still make its window: each pane's line says
    /// that, not tmux's words of a refusal.
    #[test]
    fn a_new_session_tmux_does_not_answer_fails_its_panes_with_the_late_line() {
        let (_t, w, r) = rig("latenewsession", &[]);
        let a = format!("{r}/a");
        w.late_on.borrow_mut().push("new-session".into());
        put(&w, one_window((0..2).map(|k| pane_json(k, Some(&a), "", Value::Null)).collect()));
        let (report, _) = restore(&w, "latest").unwrap();
        let late = "failed: tmux did not answer new-session in 2 s; it may still do it, so the session may be there: look before you restore again";
        for (k, line) in report.lines().take(2).enumerate() {
            assert!(line.starts_with(&format!("s:0.{k}  {late}")), "{report}");
        }
    }

    /// #2695: a split tmux does not answer may still make its pane: the pane's line says that, not
    /// tmux's words of a refusal.
    #[test]
    fn a_split_tmux_does_not_answer_fails_its_pane_with_the_late_line() {
        let (_t, w, r) = rig("latesplit", &[]);
        let a = format!("{r}/a");
        w.late_on.borrow_mut().push("split-window".into());
        put(&w, one_window((0..2).map(|k| pane_json(k, Some(&a), "", Value::Null)).collect()));
        let (report, _) = restore(&w, "latest").unwrap();
        let line = "s:0.1  failed: tmux did not answer split-window in 2 s; it may still do it, so the pane may be there: look before you restore again (shell)";
        assert_eq!(report.lines().nth(1), Some(line), "{report}");
    }

    /// #2695: a `new-window` tmux makes but does not answer in 2 s is found by the listing after it,
    /// as an answered one is: the window is made, its split too, and no line says it was late.
    #[test]
    fn a_late_new_window_the_listing_finds_is_taken_as_made() {
        let (_t, w, r) = rig("latewindowmade", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.made_late_on.borrow_mut().push("new-window".into());
        put(&w, two_windows(&a, &b));
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(report.contains(&format!("s:1.1  restored: shell in {b}\n")), "{report}");
        assert!(
            report.ends_with("restored 3 of 3 panes, 0 already there or running, 0 failed\n"),
            "{report}"
        );
        assert!(!report.contains("did not answer"), "{report}");
        assert_eq!(code, 0);
    }

    /// #2695: a `new-session` tmux does not answer in 2 s is not listed, even when tmux made it:
    /// with no listing before it, another client's panes would count as new. Its window and the
    /// session's other window fail with the late line, and no second `new-session` is sent.
    #[test]
    fn a_late_new_session_fails_its_whole_session_and_is_not_sent_again() {
        let (_t, w, r) = rig("latesessionall", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.made_late_on.borrow_mut().push("new-session".into());
        put(&w, two_windows(&a, &b));
        let (report, code) = restore(&w, "latest").unwrap();
        let count = |c: &str| writes(&w).iter().filter(|a| a[0] == c).count();
        assert_eq!((count("new-session"), count("new-window")), (1, 0), "{:?}", writes(&w));
        let late = "failed: tmux did not answer new-session in 2 s; it may still do it, so the session may be there: look before you restore again";
        for at in ["s:0.0", "s:1.0", "s:1.1"] {
            assert!(report.contains(&format!("{at}  {late} (shell)\n")), "{at}: {report}");
        }
        assert_eq!(code, 4);
    }

    /// #2695: a `new-window` tmux does not answer in 2 s whose listing after it fails may still
    /// land: its panes fail with the late line, not with the listing's words.
    #[test]
    fn a_late_new_window_whose_listing_fails_fails_with_the_late_line() {
        let (_t, w, r) = rig("latewindowunlisted", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.late_on.borrow_mut().push("new-window".into());
        // the listings: 0 after the new-session, 1 before the new-window, 2 after it
        w.refused_lists.borrow_mut().push(2);
        put(&w, two_windows(&a, &b));
        let (report, _) = restore(&w, "latest").unwrap();
        let late = "s:1.0  failed: tmux did not answer new-window in 2 s; it may still do it, so the window may be there: look before you restore again (shell)\n";
        assert!(report.contains(late), "{report}");
    }

    /// #2695: a late `new-session` fails only its own session. A pane of it the plan failed keeps
    /// its own reason, its Claude comes off the progress total, and another session is made.
    #[test]
    fn a_late_new_session_leaves_the_other_sessions_and_the_failed_panes_alone() {
        let (_t, w, r) = rig("latesessionother", &[ID, ID2, ID3]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        w.late_on.borrow_mut().push("new-session -d -s s".into());
        let fault = with_fault(claude_run(Some(ID3), Some(&acct), Some(&b)), "its flags could not be read");
        put(
            &w,
            json!([
                { "name": "s", "windows": [
                    { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                        pane_json(0, Some(&a), "", Value::Null) ] },
                    { "index": 1, "name": "w1", "auto_name": true, "layout": LAY2, "panes": [
                        pane_json(0, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))),
                        pane_json(1, Some(&b), "", fault) ] } ] },
                { "name": "t", "windows": [
                    { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                        pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] } ] }
            ]),
        );
        let (report, _) = restore(&w, "latest").unwrap();
        let late = "s:1.0  failed: tmux did not answer new-session in 2 s; it may still do it, so the session may be there: look before you restore again (claude";
        assert!(report.contains(late), "{report}");
        let own = format!("s:1.1  failed: its flags could not be read (claude 2d3e4f50 ({acct}))\n");
        assert!(report.contains(&own), "{report}");
        assert!(report.contains("t:0.0  restored: "), "{report}");
        assert_eq!(*w.progress.borrow(), ["starting Claude 1 of 1: t:0.0"]);
    }

    /// #2695: a late `new-window` fails its own window alone: the session's next window is made.
    #[test]
    fn a_late_new_window_leaves_the_next_window_of_its_session_made() {
        let (_t, w, r) = rig("latewindownext", &[]);
        let a = format!("{r}/a");
        w.late_on.borrow_mut().push("new-window -d -t =s:1".into());
        let window = |i: u32| {
            json!({ "index": i, "name": format!("w{i}"), "auto_name": true, "layout": LAY2, "panes": [
            pane_json(0, Some(&a), "", Value::Null) ] })
        };
        put(&w, json!([{ "name": "s", "windows": [window(0), window(1), window(2)] }]));
        let (report, _) = restore(&w, "latest").unwrap();
        let late = "s:1.0  failed: tmux did not answer new-window in 2 s; it may still do it, so the window may be there: look before you restore again (shell)\n";
        assert!(report.contains(late), "{report}");
        assert!(report.contains(&format!("s:2.0  restored: shell in {a}\n")), "{report}");
    }

    /// #2695: a split tmux makes but does not answer in 2 s is found by the listing after it, in
    /// the window it splits: the pane is restored.
    #[test]
    fn a_late_split_the_listing_finds_is_taken_as_made() {
        let (_t, w, r) = rig("latesplitmade", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.made_late_on.borrow_mut().push("split-window".into());
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&b), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(report.contains(&format!("s:0.1  restored: shell in {b}\n")), "{report}");
        assert_eq!(code, 0);
    }

    /// #2695: after a split tmux does not answer, only a new pane in the window it splits is
    /// taken. Here tmux makes none there, and another client opens a window in the same session
    /// meanwhile: its pane is not taken, and the split's pane fails with the late line.
    #[test]
    fn a_late_split_takes_no_pane_of_another_window() {
        let (_t, w, r) = rig("latesplitother", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.made_late_on.borrow_mut().push("split-window".into());
        w.vanish_on.borrow_mut().push("split-window".into());
        w.foreign_on.borrow_mut().push(("split-window".into(), "s".into(), "5".into()));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&b), "", Value::Null),
            ]),
        );
        let (report, _) = restore(&w, "latest").unwrap();
        let line = "s:0.1  failed: tmux did not answer split-window in 2 s; it may still do it, so the pane may be there: look before you restore again (shell)";
        assert_eq!(report.lines().nth(1), Some(line), "{report}");
    }

    /// #2695: a `new-window` tmux does not answer in 2 s, whose window lands after the listing
    /// after it and before anything else reads the server: a self-named window whose claude has
    /// marked no session yet. It is not made again, as a read of the server would place it at
    /// another index and resume the same conversation twice: its pane fails with the late line,
    /// which tells the user the window may be there.
    #[test]
    fn a_late_new_window_that_lands_after_its_listing_is_not_made_again() {
        let (_t, w, r) = rig("latewindowlands", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        let first = live("s", 0, "w0", true);
        *w.panes.borrow_mut() = Some(vec![first.clone()]);
        let landed = LayoutPane {
            runs: Runs::Claude(None),
            claude_session: None,
            ..live("s", 1, "2.1.318", true)
        };
        w.panes_after.borrow_mut().push(("new-window".into(), vec![first, landed]));
        w.late_on.borrow_mut().push("new-window".into());
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&a), "", Value::Null) ] },
                { "index": 1, "name": "2.1.318", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] } ] }]),
        );
        let (report, _) = restore(&w, "latest").unwrap();
        let windows = writes(&w).iter().filter(|a| a[0] == "new-window").count();
        assert_eq!(windows, 1, "{:?}", writes(&w));
        let late = "s:1.0  failed: tmux did not answer new-window in 2 s; it may still do it, so the window may be there: look before you restore again";
        assert!(report.contains(late), "{report}");
    }

    /// #2746: when the listing after new-session is cut at each read, the window is made but not
    /// found: its first pane stays, no further pane can be split into it, and each says why. Each cut
    /// writes its line in the log, labelled `restore panes` (#2699).
    #[test]
    fn a_window_its_listing_cannot_find_fails_the_panes_it_cannot_split() {
        let (_t, w, r) = rig("noids", &[]);
        let a = format!("{r}/a");
        w.cut_lists.borrow_mut().extend([0, 1, 2]);
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            report,
            format!(
                "s:0.0  restored: shell in {a}\n\
                 s:0.1  failed: no window to split into: tmux cut the pane listing three times (shell)\n\
                 s:0    layout from the save, 1 of 2 panes\n\
                 s:0    made, but tmux cut the pane listing three times, so its layout, place and names are not set\n\
                 restored 1 of 2 panes, 0 already there or running, 1 failed\n"
            )
        );
        assert_eq!(code, 3);
        let want = [
            "tmux cut restore panes -, try 1 of 3",
            "tmux cut restore panes -, try 2 of 3",
            "tmux cut the restore panes - three times",
        ];
        assert_eq!(child_log("layout::restore::tests::restore_log_child", "panes"), want);
    }

    /// #2746: a split after which the listing finds two new panes in its window, as when another
    /// client split it too, fails that pane with both ids: none is taken by a guess. The next split
    /// goes from the last pane made.
    #[test]
    fn a_split_the_listing_finds_two_new_panes_for_fails_that_pane_alone() {
        let (_t, w, r) = rig("nopane", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.twin_on.borrow_mut().push(format!("split-window -d -t %1 -c {b}"));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&b), "", Value::Null),
                pane_json(2, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        let failed = "s:0.1  failed: made, but tmux listed 2 new panes in window @1: %2 %3 (shell)\n";
        assert!(report.contains(failed), "{report}");
        assert!(report.contains(&format!("s:0.2  restored: shell in {a}\n")), "{report}");
        let from: Vec<String> = writes(&w).iter().filter(|a| a[0] == "split-window").map(|a| a[3].clone()).collect();
        assert_eq!(from, ["%1", "%1"], "the third pane splits from the first, not from either new one");
        assert_eq!(code, 3);
    }

    /// #2746: a new session in which the listing after it finds two new panes is made, but no pane
    /// is split into either, and the window and the pane after it say so with both ids.
    #[test]
    fn a_window_the_listing_finds_two_new_panes_for_fails_the_panes_it_cannot_split() {
        let (_t, w, r) = rig("twowindows", &[]);
        let a = format!("{r}/a");
        w.twin_on.borrow_mut().push("new-session".into());
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(!writes(&w).iter().any(|a| a[0] == "split-window"), "{:?}", writes(&w));
        let why = "tmux listed 2 new panes in the new session: %1 %2";
        for want in [
            format!("s:0.1  failed: no window to split into: {why} (shell)\n"),
            format!("s:0    made, but {why}, so its layout, place and names are not set\n"),
        ] {
            assert!(report.contains(&want), "{want}\n{report}");
        }
        assert_eq!(code, 3);
    }

    /// #2746: the listing that finds what each of new-session, split-window and new-window made,
    /// cut once, is read again: each pane is found and made once, with no second write.
    #[test]
    fn a_cut_listing_after_a_make_is_read_again_and_makes_nothing_twice() {
        // the listings: new-session's 0, after it (a new session has none before), the split's 1
        // and 2, new-window's 3 and 4; the one after each make is cut
        for (cut, made) in [(0, "new-session"), (2, "split-window"), (4, "new-window")] {
            let (_t, w, r) = rig(&format!("cutfind{cut}"), &[]);
            let a = format!("{r}/a");
            w.cut_lists.borrow_mut().push(cut);
            put(
                &w,
                json!([{ "name": "s", "windows": [
                    { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                        pane_json(0, Some(&a), "", Value::Null), pane_json(1, Some(&a), "", Value::Null) ] },
                    { "index": 1, "name": "w1", "auto_name": true, "layout": LAY2, "panes": [
                        pane_json(0, Some(&a), "", Value::Null) ] } ] }]),
            );
            let (report, code) = restore(&w, "latest").unwrap();
            let ws = writes(&w);
            for step in ["new-session", "split-window", "new-window"] {
                assert_eq!(ws.iter().filter(|a| a[0] == step).count(), 1, "{made} cut: {step}: {ws:?}");
            }
            assert!(
                report.ends_with("restored 3 of 3 panes, 0 already there or running, 0 failed\n"),
                "{made} cut: {report}"
            );
            assert_eq!(code, 0, "{made} cut");
        }
    }

    /// #2746: the listing before a make cut at each of its three reads makes nothing: the pane
    /// fails with the listing's words, and no split-window is written.
    #[test]
    fn a_listing_before_a_make_cut_three_times_makes_nothing() {
        let (_t, w, r) = rig("cutbefore", &[]);
        let a = format!("{r}/a");
        // 0 is the listing after new-session, 1 to 3 the split's before it
        w.cut_lists.borrow_mut().extend([1, 2, 3]);
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(!writes(&w).iter().any(|a| a[0] == "split-window"), "{:?}", writes(&w));
        assert!(report.contains(&format!("s:0.0  restored: shell in {a}\n")), "{report}");
        let why = "not made: tmux cut the pane listing three times";
        assert!(report.contains(&format!("s:0.1  failed: {why} (shell)\n")), "{report}");
        assert_eq!(code, 3);
    }

    /// A save of session `s`: window 0 of one pane in `a`, window 1 of two, in `a` and `b`.
    fn two_windows(a: &str, b: &str) -> Value {
        json!([{ "name": "s", "windows": [
            { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                pane_json(0, Some(a), "", Value::Null) ] },
            { "index": 1, "name": "w1", "auto_name": true, "layout": LAY2, "panes": [
                pane_json(0, Some(a), "", Value::Null), pane_json(1, Some(b), "", Value::Null) ] } ] }])
    }

    /// #2746: a window another client opens in another session at the time of a new-window is not
    /// in the listing of the restore's session: the new window is found, and its split made.
    #[test]
    fn a_window_made_in_another_session_meanwhile_leaves_the_new_window_found() {
        let (_t, w, r) = rig("foreign", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.foreign_on.borrow_mut().push(("new-window".into(), "other".into(), "1".into()));
        put(&w, two_windows(&a, &b));
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(report.contains(&format!("s:1.1  restored: shell in {b}\n")), "{report}");
        assert!(
            report.ends_with("restored 3 of 3 panes, 0 already there or running, 0 failed\n"),
            "{report}"
        );
        assert_eq!(code, 0);
    }

    /// #2746: a new window whose pane closed at once is not taken for another client's window,
    /// one in another session at the same index or one in the restore's session at another: the
    /// pane fails as one that closed, and the next pane makes the window again.
    #[test]
    fn a_new_window_gone_at_once_never_takes_another_window_for_it() {
        for (session, index) in [("other", "1"), ("s", "5")] {
            let (_t, w, r) = rig(&format!("foreigngone{session}"), &[]);
            let (a, b) = (format!("{r}/a"), format!("{r}/b"));
            w.vanish_on.borrow_mut().push("new-window".into());
            w.foreign_on.borrow_mut().push(("new-window".into(), session.into(), index.into()));
            put(&w, two_windows(&a, &b));
            let (report, code) = restore(&w, "latest").unwrap();
            assert!(
                report.contains(&format!("s:1.0  failed: {LISTED_GONE} (shell)\n")),
                "{session}:{index}: {report}"
            );
            assert!(
                report.contains(&format!("s:1.1  restored: shell in {b}\n")),
                "{session}:{index}: {report}"
            );
            let windows = writes(&w).iter().filter(|a| a[0] == "new-window").count();
            assert_eq!(windows, 2, "{session}:{index}: {:?}", writes(&w));
            assert_eq!(code, 3, "{session}:{index}");
        }
    }

    /// #2746: a first pane that closed before the listing after its new-session found it fails as
    /// one that closed, and the next pane makes the session again.
    #[test]
    fn a_first_pane_gone_before_its_listing_fails_and_the_next_makes_the_window() {
        let (_t, w, r) = rig("gonefirst", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        w.vanish_on.borrow_mut().push("new-session".into());
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&b), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        let sessions = writes(&w).iter().filter(|a| a[0] == "new-session").count();
        assert_eq!(sessions, 2, "{:?}", writes(&w));
        assert!(report.contains(&format!("s:0.0  failed: {LISTED_GONE} (shell)\n")), "{report}");
        assert!(report.contains(&format!("s:0.1  restored: shell in {b}\n")), "{report}");
        assert_eq!(code, 3);
    }

    /// #2746: a Claude first pane that closed before the listing after its new-session found it
    /// fails as one that ended before it started, as when the read of its start finds it closed.
    #[test]
    fn a_claude_gone_before_its_listing_fails_as_one_that_ended() {
        let (_t, w, r) = rig("goneclaude", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        w.vanish_on.borrow_mut().push("new-session".into());
        put(
            &w,
            one_window(vec![pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b)))]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        let ended = format!("s:0.0  failed: claude 0b5e7c1a ended before it started: its pane closed (claude 0b5e7c1a ({acct}))\n");
        assert!(report.contains(&ended), "{report}");
        assert_eq!(code, 4);
    }

    /// #2746: a refused listing after a new-session, while the server's sessions hold the session
    /// or are cut at each read, takes no pane for gone: the window is made, its panes after it
    /// fail with the listing's words, and nothing is made again.
    #[test]
    fn a_refused_listing_after_a_make_of_a_session_there_or_unread_stays_lost() {
        for cuts in [0, 3] {
            let (_t, w, r) = rig(&format!("refused{cuts}"), &[]);
            let a = format!("{r}/a");
            // 0 is the listing after new-session
            w.refused_lists.borrow_mut().push(0);
            w.sessions_cut.set(cuts);
            put(
                &w,
                one_window(vec![
                    pane_json(0, Some(&a), "", Value::Null),
                    pane_json(1, Some(&a), "", Value::Null),
                ]),
            );
            let (report, code) = restore(&w, "latest").unwrap();
            let ws = writes(&w);
            assert_eq!(ws.iter().filter(|a| a[0] == "new-session").count(), 1, "{cuts}: {ws:?}");
            assert!(!ws.iter().any(|a| a[0] == "split-window"), "{cuts}: {ws:?}");
            let why = "the fake lists no session s";
            for want in [
                format!("s:0.1  failed: no window to split into: {why} (shell)\n"),
                format!("s:0    made, but {why}, so its layout, place and names are not set\n"),
            ] {
                assert!(report.contains(&want), "{cuts}: {want}\n{report}");
            }
            assert_eq!(code, 3, "{cuts}");
        }
    }

    /// #2406: each split halves the pane made last, so a window of many panes runs out of room.
    /// After each pane a split makes, `select-layout tiled` gives the next split room; the saved
    /// layout is still the last step, and gives the window its saved shape and size.
    #[test]
    fn each_split_is_followed_by_a_tiled_layout_and_the_saved_one_last() {
        let (_t, w, r) = rig("tiled", &[]);
        let a = format!("{r}/a");
        put(&w, one_window((0..3).map(|k| pane_json(k, Some(&a), "", Value::Null)).collect()));
        let (_, code) = restore(&w, "latest").unwrap();
        let split = |from: &str| argv(&["split-window", "-d", "-t", from, "-c", &a]);
        let tiled = argv(&["select-layout", "-t", "@1", "tiled"]);
        let ws = writes(&w);
        assert_eq!(ws[0][0], "new-session", "{ws:?}");
        assert_eq!(
            ws[1..],
            [
                split("%1"),
                tiled.clone(),
                split("%2"),
                tiled,
                argv(&["select-layout", "-t", "@1", LAY2])
            ]
        );
        assert_eq!(code, 0);
    }

    /// #2406: a `select-layout tiled` that tmux refuses is a note of the window, with tmux's
    /// words, and the splits go on: every pane is made.
    #[test]
    fn a_refused_tiled_layout_is_a_note_and_every_pane_is_made() {
        let (_t, w, r) = rig("tiledrefused", &[]);
        let a = format!("{r}/a");
        w.fail_on
            .borrow_mut()
            .push(("select-layout -t @1 tiled".into(), "no space for new pane".into()));
        put(&w, one_window((0..3).map(|k| pane_json(k, Some(&a), "", Value::Null)).collect()));
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report, code),
            (
                format!(
                    "s:0.0  restored: shell in {a}\n\
                     s:0.1  restored: shell in {a}\n\
                     s:0.2  restored: shell in {a}\n\
                     s:0    not rebalanced after pane s:0.1: tmux: no space for new pane\n\
                     s:0    not rebalanced after pane s:0.2: tmux: no space for new pane\n\
                     restored 3 of 3 panes, 0 already there or running, 0 failed\n"
                ),
                0
            )
        );
    }

    /// A conversation of Claude Code's default account (`""`) resumes with `CLAUDE_CONFIG_DIR`
    /// unset, as `accounts start` starts that account: set, even empty, Claude Code would look
    /// for its config there.
    #[test]
    fn the_default_account_resumes_with_the_variable_unset() {
        let (t, w, r) = rig("default", &[]);
        let b = format!("{r}/b");
        let f = crate::data::transcript::transcript_in(&t.0.join(".claude"), ID, &b).unwrap();
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "").unwrap();
        put(
            &w,
            one_window(vec![pane_json(0, Some(&b), "", claude_run(Some(ID), Some(""), Some(&b)))]),
        );
        restore(&w, "latest").unwrap();
        assert_eq!(
            writes(&w)[0].last().map(String::as_str),
            Some(
                entered(
                    &b,
                    &format!(
                        "env {STRIPPED} -u CLAUDE_CONFIG_DIR 'ANTHROPIC_CONFIG_DIR={}' 'claude' --resume '{ID}'",
                        none_of(&w)
                    )
                )
                .as_str()
            )
        );
    }

    /// A claude that `env` cannot run fails its pane alone; the window is made with the rest.
    #[test]
    fn a_claude_env_cannot_run_fails_its_pane_alone() {
        let (_t, w, r) = rig("eqclaude", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        *w.claude.borrow_mut() = "/o=p/claude".into();
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                pane_json(1, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(
            report.starts_with(&format!(
                "s:0.0  failed: COCKPIT_CLAUDE \"/o=p/claude\" holds =, which env reads as a setting (claude 0b5e7c1a ({acct}))\n\
                 s:0.1  restored: shell in {a}\n"
            )),
            "{report}"
        );
        assert_eq!(writes(&w)[0][..2], argv(&["new-session", "-d"]));
        assert_eq!(code, 3);
    }

    /// Claude panes start one at a time: each is seen started (its SessionStart mark holds its
    /// id) before the next is made, and each start prints a progress line.
    #[test]
    fn claude_panes_start_one_at_a_time_with_progress() {
        let (_t, w, r) = rig("oneatatime", &[ID, ID2, ID3]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                    pane_json(1, Some(&a), "", Value::Null),
                    pane_json(2, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))) ] },
                { "index": 1, "name": "w1", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID3), Some(&acct), Some(&b))) ] } ] }]),
        );
        let (_, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            *w.progress.borrow(),
            [
                "starting Claude 1 of 3: s:0.0",
                "starting Claude 2 of 3: s:0.2",
                "starting Claude 3 of 3: s:1.0"
            ]
        );
        // %1 after its new-session alone, %4 after its split, %7 after its new-window: each split
        // is followed by a tiled layout, which counts as a write
        let polls: Vec<(String, usize)> = w.polls.borrow().clone();
        assert_eq!(polls, [("%1".into(), 1), ("%4".into(), 4), ("%7".into(), 7)]);
        assert_eq!(code, 0);
    }

    /// A Claude that shows no SessionStart in 30 s is a note; the next one starts after it.
    #[test]
    fn a_claude_that_does_not_start_in_30_s_is_noted_and_the_next_goes_on() {
        let (_t, w, r) = rig("nostart", &[ID, ID2]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        w.session_of.borrow_mut().push(("%1".into(), Ok(Some(String::new()))));
        let before = w.now();
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                pane_json(1, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(
            report.contains("\ns:0    claude 0b5e7c1a in %1 did not start in 30 s\n"),
            "{report}"
        );
        assert!(
            report.contains(&format!("s:0.1  restored: claude 1c2d3e4f ({acct}) in {b}\n")),
            "{report}"
        );
        let waited = w.now().duration_since(before).unwrap();
        assert!(waited >= Duration::from_secs(30) && waited < Duration::from_secs(31), "{waited:?}");
        assert_eq!(w.progress.borrow().len(), 2);
        assert_eq!(code, 0);
    }

    /// A Claude whose pane closes before its SessionStart ended: that pane fails with tmux's
    /// words, and the next split goes from the last pane that is there.
    #[test]
    fn a_claude_that_ends_before_it_starts_fails_its_pane() {
        let (_t, w, r) = rig("ended", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        w.session_of.borrow_mut().push(("%2".into(), Ok(None)));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                pane_json(2, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        let why = format!("s:0.1  failed: claude 0b5e7c1a ended before it started: its pane closed (claude 0b5e7c1a ({acct}))\n");
        assert!(report.contains(&why), "{report}");
        let from: Vec<String> = writes(&w).iter().filter(|a| a[0] == "split-window").map(|a| a[3].clone()).collect();
        assert_eq!(from, ["%1", "%1"]);
        assert_eq!(code, 3);
    }

    /// #2701: a later Claude whose start tmux cut at each read is kept, with a note that says
    /// so: it is restored, and the next split goes from it, as from a pane that is there.
    #[test]
    fn a_claude_whose_start_read_was_cut_is_kept_with_a_note() {
        let (_t, w, r) = rig("startcut", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        let cut = "tmux cut the read of pane %2 three times";
        w.session_of.borrow_mut().push(("%2".into(), Err(cut.into())));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                pane_json(2, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(
            report.contains(&format!("s:0.1  restored: claude 0b5e7c1a ({acct}) in {b}\n")),
            "{report}"
        );
        assert!(
            report.contains(&format!("\ns:0    claude 0b5e7c1a in %2: its start could not be read: {cut}\n")),
            "{report}"
        );
        let from: Vec<String> = writes(&w).iter().filter(|a| a[0] == "split-window").map(|a| a[3].clone()).collect();
        assert_eq!(from, ["%1", "%2"]);
        assert_eq!(code, 0);
    }

    /// A first pane is alone in its window while it is waited for: when its Claude ends, the
    /// window (and a new session) closes with it, so the window is made again from the next pane.
    #[test]
    fn a_first_claude_that_ends_makes_its_window_again_from_the_next_pane() {
        let (_t, w, r) = rig("firstended", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        w.session_of.borrow_mut().push(("%1".into(), Ok(None)));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                pane_json(1, Some(&a), "", Value::Null),
                pane_json(2, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            report,
            format!(
                "s:0.0  failed: claude 0b5e7c1a ended before it started: its pane closed (claude 0b5e7c1a ({acct}))\n\
                 s:0.1  restored: shell in {a}\n\
                 s:0.2  restored: shell in {a}\n\
                 s:0    layout from the save, 2 of 3 panes\n\
                 restored 2 of 3 panes, 0 already there or running, 1 failed\n"
            )
        );
        let ws = writes(&w);
        let made: Vec<&str> = ws.iter().map(|a| a[0].as_str()).collect();
        assert_eq!(
            made,
            ["new-session", "new-session", "split-window", "select-layout", "select-layout"]
        );
        assert_eq!(ws[2][3], "%2", "the split goes from the window made again");
        assert_eq!(code, 3);
    }

    /// #1796: the folder `r` and the report of a restore of the pane `pane` makes of `r`, alone in
    /// window `s:0`, which closes before it runs (tmux answers `%1` with no pane), while its folder
    /// `b` is removed as tmux makes it: after the plan's check, as a folder can go at any time.
    /// With `home_goes`, the folder removed is `r` itself, HOME and the saves' folder too (#2689).
    fn closed_as_b_goes(name: &str, home_goes: bool, pane: impl FnOnce(&str) -> Value) -> (String, String) {
        let (t, w, r) = rig(name, &[ID]);
        put(&w, one_window(vec![pane(&r)]));
        let (at, inside) = std::sync::mpsc::channel();
        let (let_go, go_on) = std::sync::mpsc::channel();
        let home = t.0.clone();
        let run = std::thread::spawn(move || {
            let w = Fake::new(&home);
            *w.panes.borrow_mut() = Some(Vec::new());
            w.session_of.borrow_mut().push(("%1".into(), Ok(None)));
            w.command_read.borrow_mut().push(("%1".into(), Ok(None)));
            *w.stall.borrow_mut() = Some((at, go_on));
            restore(&w, "latest").map(|(report, _)| report)
        });
        inside.recv_timeout(Duration::from_secs(10)).expect("the restore made no step");
        std::fs::remove_dir_all(if home_goes { r.clone() } else { format!("{r}/b") }).unwrap();
        let_go.send(()).unwrap();
        let report = run.join().unwrap().unwrap();
        (r, report)
    }

    /// #1796: a Claude pane and an ssh pane that close before they run, their folder gone by then,
    /// fail for the folder, as their own `cd` stopped them, in the plan's words.
    #[test]
    fn a_pane_that_closes_first_once_its_folder_is_gone_fails_for_the_folder() {
        let (r, report) = closed_as_b_goes("goneclaude", false, |r| {
            let b = format!("{r}/b");
            pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&format!("{r}/acct")), Some(&b)))
        });
        let failed = |r: &str, what: &str| {
            format!(
                "s:0.0  failed: folder gone: {r}/b ({what})\n\
                 s:0    failed: no pane restored\n\
                 restored 0 of 1 panes, 0 already there or running, 1 failed\n"
            )
        };
        assert_eq!(report, failed(&r, &format!("claude 0b5e7c1a ({r}/acct)")));
        let (r, report) = closed_as_b_goes("gonessh", false, |r| pane_json(0, Some(&format!("{r}/b")), "", ssh_run()));
        assert_eq!(report, failed(&r, "ssh -p 2222 u@h"));
    }

    /// #2689: an ssh pane with no folder saved, started in your home folder, that closes before
    /// it runs once that folder is gone fails for it, and its line says it was your home folder.
    /// The report is not kept, as the saves' folder went with it.
    #[test]
    fn a_home_pane_that_closes_first_once_your_home_folder_is_gone_fails_for_it() {
        let (r, report) = closed_as_b_goes("gonehome", true, |_| pane_json(0, None, "", ssh_run()));
        let want = [
            format!("s:0.0  failed: folder gone: {r}, your home folder: none was saved (ssh -p 2222 u@h)"),
            "s:0    failed: no pane restored".into(),
            "restored 0 of 1 panes, 0 already there or running, 1 failed".into(),
        ];
        assert_eq!(report.lines().take(3).collect::<Vec<_>>(), want, "{report}");
    }

    /// #1796: an ssh pane is waited for as a Claude pane is. A first one that closes before tmux
    /// names it ssh, its folder still there, ended: it fails, and its window, closed with it, is
    /// made again from the next pane.
    #[test]
    fn a_first_ssh_pane_that_ends_makes_its_window_again_from_the_next_pane() {
        let (_t, w, r) = rig("sshended", &[]);
        let a = format!("{r}/a");
        w.command_read.borrow_mut().push(("%1".into(), Ok(None)));
        put(
            &w,
            one_window(vec![pane_json(0, Some(&a), "", ssh_run()), pane_json(1, Some(&a), "", Value::Null)]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            report,
            format!(
                "s:0.0  failed: ssh ended before it started: its pane closed (ssh -p 2222 u@h)\n\
                 s:0.1  restored: shell in {a}\n\
                 s:0    layout from the save, 1 of 2 panes\n\
                 restored 1 of 2 panes, 0 already there or running, 1 failed\n"
            )
        );
        let made: Vec<String> = writes(&w).iter().map(|a| a[0].clone()).collect();
        assert_eq!(made, ["new-session", "new-session", "select-layout"]);
        assert_eq!(code, 3);
    }

    /// #1796: an ssh pane that tmux does not name ssh in 30 s is a note, as a Claude that does not
    /// start is, and so is a read of its command that tmux refuses. The restore goes on.
    #[test]
    fn an_ssh_pane_that_does_not_run_ssh_in_30_s_is_a_note() {
        let (_t, w, r) = rig("sshslow", &[]);
        let a = format!("{r}/a");
        w.command_read.borrow_mut().push(("%1".into(), Ok(Some("sh".into()))));
        w.command_read.borrow_mut().push(("%3".into(), Err("tmux exited 1".into())));
        let before = w.now();
        let ssh = |k: u32| json!({ "index": k, "name": "w", "auto_name": true, "layout": LAY2, "panes": [pane_json(0, Some(&a), "", ssh_run())] });
        put(&w, json!([{ "name": "s", "windows": [ssh(0), ssh(1)] }]));
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(report.contains("\ns:0    ssh in %1 did not start in 30 s\n"), "{report}");
        assert!(
            report.contains("\ns:1    ssh in %3: its start could not be read: tmux exited 1\n"),
            "{report}"
        );
        let waited = w.now().duration_since(before).unwrap();
        assert!(waited >= Duration::from_secs(30) && waited < Duration::from_secs(31), "{waited:?}");
        assert_eq!(code, 0);
    }

    /// A read of a pane's start that tmux refuses is a note: the pane may well run its Claude.
    #[test]
    fn a_start_tmux_cannot_read_is_a_note() {
        let (_t, w, r) = rig("unread", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        w.session_of.borrow_mut().push(("%1".into(), Err("tmux exited 1".into())));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                pane_json(1, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(
            report.contains(&format!("s:0.0  restored: claude 0b5e7c1a ({acct}) in {b}\n")),
            "{report}"
        );
        assert!(
            report.contains("\ns:0    claude 0b5e7c1a in %1: its start could not be read: tmux exited 1\n"),
            "{report}"
        );
        assert_eq!(writes(&w)[1][3], "%1");
        assert_eq!(code, 0);
    }

    /// The report is kept beside the saves for `tm` and the picker (tasks 4-5): its first line
    /// names the save. A restore refused before any step keeps none.
    #[test]
    fn the_report_is_kept_beside_the_saves() {
        let (_t, w, r) = rig("kept", &[]);
        put(&w, one_window(vec![pane_json(0, Some(&format!("{r}/a")), "", Value::Null)]));
        let kept = w.dir().join("last-restore.txt");
        w.readonly.set(true);
        restore(&w, "latest").unwrap_err();
        assert!(!kept.exists(), "a refused restore keeps no report");
        w.readonly.set(false);
        let (report, _) = restore(&w, "latest").unwrap();
        assert_eq!(
            std::fs::read_to_string(&kept).unwrap(),
            format!("restore of 1795951160000-manual.json\n{report}")
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(super::super::saves(&w.dir()).unwrap(), ["1795951160000-manual.json"], "no save");
    }

    /// A report that cannot be kept says so on its last line; the panes are made all the same.
    #[test]
    fn a_report_that_cannot_be_kept_says_so() {
        let (_t, w, r) = rig("notkept", &[]);
        put(&w, one_window(vec![pane_json(0, Some(&format!("{r}/a")), "", Value::Null)]));
        std::fs::create_dir_all(w.dir().join("last-restore.txt/x")).unwrap();
        let (report, code) = restore(&w, "latest").unwrap();
        let last = report.lines().last().unwrap_or_default();
        assert!(last.starts_with("the report was not kept: "), "{report}");
        assert!(report.contains("restored 1 of 1 panes"), "{report}");
        assert_eq!(code, 0);
    }

    /// A saved layout with no size gives a new session tmux's default size, and says so.
    #[test]
    fn a_new_session_with_no_saved_size_says_so() {
        let (_t, w, r) = rig("nosize", &[]);
        let a = format!("{r}/a");
        put(
            &w,
            json!([{ "name": "s", "windows": [
            { "index": 0, "name": "w0", "auto_name": true, "layout": "lay", "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        let (report, _) = restore(&w, "latest").unwrap();
        assert!(!writes(&w)[0].contains(&"-x".to_string()), "{:?}", writes(&w));
        assert!(
            report.contains("\ns:0    made at tmux's default size: the saved layout \"lay\" gives none\n"),
            "{report}"
        );
    }

    /// A pane whose program exits at once closes; the split that targets it then fails with
    /// tmux's words, and the window keeps what was made.
    #[test]
    fn a_pane_gone_before_its_split_is_failed_with_tmuxs_words() {
        let (_t, w, r) = rig("gone", &[]);
        let a = format!("{r}/a");
        w.fail_on.borrow_mut().push(("split-window".into(), "can't find pane: %1".into()));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&a), "", Value::Null),
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            report,
            format!(
                "s:0.0  restored: shell in {a}\n\
                 s:0.1  failed: tmux: can't find pane: %1 (shell)\n\
                 s:0    layout from the save, 1 of 2 panes\n\
                 restored 1 of 2 panes, 0 already there or running, 1 failed\n"
            )
        );
        assert!(writes(&w).iter().any(|a| a[0] == "select-layout"));
        assert_eq!(code, 3);
    }

    #[test]
    fn the_exit_says_all_part_or_none() {
        let (_t, w, r) = rig("exit", &[]);
        let a = format!("{r}/a");
        put(&w, one_window(vec![pane_json(0, Some(&a), "", Value::Null)]));
        w.fail_on.borrow_mut().push(("new-session".into(), "duplicate session: s".into()));
        assert_eq!(restore(&w, "latest").unwrap().1, 4, "every pane to restore failed");
        w.fail_on.borrow_mut().clear();
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "w0", true)]);
        w.writes.borrow_mut().clear();
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.as_str(), code),
            (
                "s:0.0  already there\nrestored 0 of 1 panes, 1 already there or running, 0 failed\n",
                0
            )
        );
        assert_eq!(writes(&w), Vec::<Vec<String>>::new(), "nothing to do writes nothing");
    }

    /// #2429: tmux refuses the `new-session` of a session the plan did not find, as another
    /// client (tmux-continuum) made it during the restore. The server is read again, and the
    /// saved window is added to that session with `new-window`.
    #[test]
    fn a_session_made_during_the_restore_gets_its_windows_added() {
        let (_t, w, r) = rig("madeduring", &[]);
        let a = format!("{r}/a");
        put(
            &w,
            json!([
                { "name": "alpha", "windows": [
                    { "index": 1, "name": "a", "auto_name": false, "layout": LAY2, "panes": [pane_json(1, Some(&a), "", Value::Null)] } ] },
                { "name": "beta", "windows": [
                    { "index": 1, "name": "b", "auto_name": false, "layout": "lay", "panes": [pane_json(1, Some(&a), "", Value::Null)] } ] } ]),
        );
        // beta's layout gives no size, so a note the refused new-session left would show. The plan
        // reads no pane, as `tm -r` plans against its placeholder session.
        *w.up.borrow_mut() = Ok(false);
        *w.panes.borrow_mut() = Some(vec![live("beta", 0, "bash", true)]);
        w.fail_on
            .borrow_mut()
            .push(("new-session -d -s beta".into(), "duplicate session: beta".into()));
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(
            writes(&w)
                .iter()
                .any(|a| a.starts_with(&argv(&["new-window", "-d", "-t", "=beta:1", "-n", "b"]))),
            "{:?}",
            writes(&w)
        );
        assert_eq!(
            (report, code),
            (
                format!(
                    "alpha:1.1  restored: shell in {a}\n\
                     beta:1.1  restored: shell in {a}\n\
                     restored 2 of 2 panes, 0 already there or running, 0 failed\n"
                ),
                0
            )
        );
    }

    /// #2429: a window made during the restore, after the plan, is matched as a live session's
    /// is: its panes are already there, and its Claude comes off the progress total.
    #[test]
    fn a_window_made_during_the_restore_is_already_there() {
        let (_t, w, r) = rig("theremade", &[ID, ID2]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        put(
            &w,
            json!([
                { "name": "beta", "windows": [
                    { "index": 1, "name": "b", "auto_name": false, "layout": LAY2, "panes": [
                        pane_json(1, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] } ] },
                { "name": "alpha", "windows": [
                    { "index": 1, "name": "a", "auto_name": false, "layout": LAY2, "panes": [
                        pane_json(1, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))) ] } ] } ]),
        );
        *w.up.borrow_mut() = Ok(false);
        // beta's window, named by hand, with a shell in it
        *w.panes.borrow_mut() = Some(vec![live("beta", 1, "b", false)]);
        w.fail_on
            .borrow_mut()
            .push(("new-session -d -s beta".into(), "duplicate session: beta".into()));
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            report.lines().next(),
            Some("beta:1.1  already there, no claude 0b5e7c1a in it"),
            "{report}"
        );
        assert!(
            !writes(&w)
                .iter()
                .any(|a| a[0] == "new-window" && a.get(3).is_some_and(|t| t.starts_with("=beta:"))),
            "{:?}",
            writes(&w)
        );
        assert_eq!(
            w.progress.borrow().last().map(String::as_str),
            Some("starting Claude 1 of 1: alpha:1.1")
        );
        assert_eq!(
            (report.lines().last(), code),
            (Some("restored 1 of 2 panes, 1 already there or running, 0 failed"), 0)
        );
    }

    /// #2429: a read of the server after a refused `new-session` that fails is said with tmux's
    /// words, and nothing takes its place.
    #[test]
    fn a_refused_session_whose_reread_fails_says_both() {
        let (_t, w, r) = rig("rereadfails", &[]);
        let a = format!("{r}/a");
        put(&w, one_window(vec![pane_json(0, Some(&a), "", Value::Null)]));
        *w.up.borrow_mut() = Ok(false);
        *w.panes.borrow_mut() = None;
        w.fail_on.borrow_mut().push(("new-session".into(), "duplicate session: s".into()));
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.lines().next(), code),
            (
                Some("s:0.0  failed: tmux: duplicate session: s, and the live read after it failed: tmux is not reachable (shell)"),
                4
            )
        );
    }

    /// #2429: a read after a refused `new-session` that leaves rows out is said with tmux's
    /// words, and what it read is not matched.
    #[test]
    fn a_refused_session_whose_reread_leaves_rows_out_says_both() {
        let (_t, w, r) = rig("rereadleft", &[]);
        let a = format!("{r}/a");
        put(&w, one_window(vec![pane_json(0, Some(&a), "", Value::Null)]));
        *w.up.borrow_mut() = Ok(false);
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "w0", true)]);
        w.left_out.set(1);
        w.fail_on.borrow_mut().push(("new-session".into(), "duplicate session: s".into()));
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.lines().next(), code),
            (
                Some(
                    "s:0.0  failed: tmux: duplicate session: s, and the live read after it left out 1 pane whose row did not parse (shell)"
                ),
                4
            )
        );
    }

    /// #2429: a session there after a refused `new-session` whose windows cannot be matched
    /// again, as no window index is free, fails with tmux's words and why.
    #[test]
    fn a_refused_session_whose_windows_cannot_be_matched_again_says_both() {
        let (_t, w, r) = rig("rematchfails", &[]);
        let a = format!("{r}/a");
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": u32::MAX, "name": "x", "auto_name": false, "layout": LAY2, "panes": [pane_json(0, Some(&a), "", Value::Null)] } ] }]),
        );
        *w.up.borrow_mut() = Ok(false);
        // the last index, held by a window of another name
        *w.panes.borrow_mut() = Some(vec![live("s", u32::MAX, "y", false)]);
        w.fail_on.borrow_mut().push(("new-session".into(), "duplicate session: s".into()));
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(
            (report.lines().next(), code),
            (
                Some(
                    "s:4294967295.0  failed: tmux: duplicate session: s, and its windows were not matched again: no window index is free (shell)"
                ),
                4
            )
        );
    }

    #[test]
    fn readonly_refuses_before_any_step() {
        let (_t, w, r) = rig("ro", &[]);
        put(&w, one_window(vec![pane_json(0, Some(&format!("{r}/a")), "", Value::Null)]));
        w.readonly.set(true);
        assert_eq!(restore(&w, "latest"), Err("COCKPIT_READONLY is set: nothing restored".into()));
        assert_eq!(writes(&w), Vec::<Vec<String>>::new());
    }

    /// A restore holds the folder alone from its plan to its last step: while a plan or a list
    /// holds it shared, the restore waits, with nothing made.
    #[test]
    fn a_restore_waits_for_the_folder_and_then_holds_it_alone() {
        let (t, w, r) = rig("restorelock", &[]);
        put(&w, one_window(vec![pane_json(0, Some(&format!("{r}/a")), "", Value::Null)]));
        let shared = super::super::lock(&w.dir(), libc::LOCK_SH).unwrap();
        let home = t.0.clone();
        let run = std::thread::spawn(move || {
            let w = Fake::new(&home);
            *w.panes.borrow_mut() = Some(Vec::new());
            let out = restore(&w, "latest");
            (out, writes(&w).len())
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!run.is_finished(), "the restore went on while a plan held the folder");
        drop(shared);
        let (out, made) = run.join().unwrap();
        assert_eq!(out.map(|(_, code)| code), Ok(0));
        assert_eq!(made, 2, "new-session and select-layout");
    }

    /// #1691 task 6: an automatic save that comes while a restore runs makes no save of the
    /// half-restored layout. It waits as long as a save does, then records that it skipped.
    #[test]
    fn an_automatic_save_while_a_restore_runs_is_skipped_and_recorded() {
        let (t, w, r) = rig("autorestore", &[]);
        put(&w, one_window(vec![pane_json(0, Some(&format!("{r}/a")), "", Value::Null)]));
        let (at, inside) = std::sync::mpsc::channel();
        let (let_go, go_on) = std::sync::mpsc::channel();
        let home = t.0.clone();
        let run = std::thread::spawn(move || {
            let w = Fake::new(&home);
            *w.panes.borrow_mut() = Some(Vec::new());
            *w.stall.borrow_mut() = Some((at, go_on));
            restore(&w, "latest").map(|(_, code)| code)
        });
        inside
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the restore made no step");
        assert_eq!(go(&w, &["save", "--auto", "event"]), Ok(String::new()));
        let_go.send(()).unwrap();
        assert_eq!(run.join().unwrap(), Ok(0));
        let why = format!("another layout command held {} for 2 s", w.dir().display());
        assert_eq!(*w.last.borrow(), format!("1795951160\tevent\tskipped: {why}"));
        assert_eq!(super::super::saves(&w.dir()).unwrap(), ["1795951160000-manual.json"]);
    }

    /// The saved `api` goes to 4, its index held by `build`; the saved automatic window at 4 is
    /// then no window that is there: 4 is the plan's, so it goes to the next free index.
    #[test]
    fn an_automatic_window_does_not_match_a_window_this_plan_adds() {
        let s = save(json!([{ "name": "s", "windows": [win(3, "api", false), win(4, "zsh", true)] }]));
        assert_eq!(
            fates(&s, &[live("s", 3, "build", false)]),
            [
                ("s".into(), 3, add(4, Some(("build", false)), false)),
                ("s".into(), 4, add(5, Some(("api", true)), false))
            ]
        );
    }

    /// A live pane whose row the read left out could be any window: what is there cannot be told.
    #[test]
    fn live_panes_the_read_left_out_refuse_the_plan() {
        let (_t, w, r) = rig("leftout", &[]);
        put(&w, one_window(vec![pane_json(0, Some(&format!("{r}/a")), "", Value::Null)]));
        w.left_out.set(2);
        assert_eq!(
            go(&w, &["plan", "latest"]),
            Err(Fail::Refused(
                "the live read left out 2 panes whose rows did not parse: what is there cannot be told".into()
            ))
        );
    }

    /// A pane whose claude runs no session, as a shell left where a claude ended, is no claude in
    /// the window. One whose claude runs the saved session is (#2048).
    #[test]
    fn a_window_there_whose_claude_ended_says_so() {
        let (_t, w, r) = rig("ended", &[]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "w0", true)]);
        put(
            &w,
            one_window(vec![pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b)))]),
        );
        let lines = go(&w, &["plan", "latest"]).unwrap();
        assert_eq!(
            lines.lines().next(),
            Some("s:0.0  already there, no claude 0b5e7c1a in it"),
            "{lines}"
        );
        *w.panes.borrow_mut() = Some(vec![LayoutPane {
            claude_session: Some(ID.into()),
            runs: Runs::Claude(None),
            ..live("s", 0, "w0", true)
        }]);
        let lines = go(&w, &["plan", "latest"]).unwrap();
        assert_eq!(lines.lines().next(), Some("s:0.0  already there"), "{lines}");
    }

    /// #2859: in a window that is there, a claude its hook has not marked yet runs the saved
    /// conversation by its argv: the pane's line names the live pane it runs in. Once the hook
    /// marked the pane with another session, as after a `/clear`, the argv is not read.
    #[test]
    fn a_window_there_names_the_pane_whose_argv_resumes_its_claude() {
        let (_t, w, r) = rig("unmarked", &[]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let unmarked = LayoutPane {
            runs: Runs::Claude(Some(["claude", "--resume", ID].map(String::from).to_vec())),
            ..live("s", 0, "api", false)
        };
        *w.panes.borrow_mut() = Some(vec![unmarked.clone()]);
        put(
            &w,
            json!([{ "name": "s", "windows": [{ "index": 0, "name": "api", "auto_name": false, "layout": LAY2, "panes": [
                pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] }] }]),
        );
        let lines = go(&w, &["plan", "latest"]).unwrap();
        assert_eq!(
            lines.lines().next(),
            Some("s:0.0  already there, claude 0b5e7c1a runs in %0"),
            "{lines}"
        );
        *w.panes.borrow_mut() = Some(vec![LayoutPane {
            claude_session: Some(ID2.into()),
            ..unmarked
        }]);
        let lines = go(&w, &["plan", "latest"]).unwrap();
        assert_eq!(
            lines.lines().next(),
            Some("s:0.0  already there, no claude 0b5e7c1a in it"),
            "{lines}"
        );
    }

    /// #2859: a saved window whose claude runs, by its argv alone, in a pane joined to a live
    /// window another saved window matched is added, and its pane is a shell: its conversation
    /// runs in that live pane already, and is not resumed twice.
    #[test]
    fn a_pane_whose_claude_runs_by_its_argv_in_another_window_is_a_shell() {
        let (_t, w, r) = rig("joinedargv", &[ID2]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let first = LayoutPane {
            runs: Runs::Claude(None),
            claude_session: Some(ID.into()),
            ..live("s", 0, "2.1.318", true)
        };
        let joined = LayoutPane {
            pane: 1,
            id: "%1".into(),
            runs: Runs::Claude(Some(["claude", "--resume", ID2].map(String::from).to_vec())),
            ..live("s", 0, "2.1.318", true)
        };
        *w.panes.borrow_mut() = Some(vec![first, joined]);
        put(
            &w,
            json!([{ "name": "s", "windows": [
                { "index": 0, "name": "2.1.318", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))) ] },
                { "index": 1, "name": "2.1.318", "auto_name": true, "layout": LAY2, "panes": [
                    pane_json(0, Some(&b), "", claude_run(Some(ID2), Some(&acct), Some(&b))) ] } ] }]),
        );
        let lines = go(&w, &["plan", "latest"]).unwrap();
        let shell = format!("s:1.0  already running in %1: claude 1c2d3e4f, a shell in {b}\n");
        assert!(lines.contains(&shell), "{lines}");
    }

    #[test]
    fn a_window_made_with_fewer_panes_says_how_many() {
        let (_t, w, r) = rig("fewer", &[]);
        let a = format!("{r}/a");
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", Value::Null),
                pane_json(1, Some(&format!("{r}/gone")), "", Value::Null),
            ]),
        );
        let lines = go(&w, &["plan", "latest"]).unwrap();
        assert!(lines.contains("s:0    layout from the save, 1 of 2 panes\n"), "{lines}");
    }

    #[test]
    fn more_failures_name_their_cause() {
        let (_t, w, r) = rig("more", &[]);
        let b = format!("{r}/b");
        let rows: Vec<(Value, &str)> = vec![
            (
                pane_json(0, Some(&b), "", claude_run(Some("x; rm"), None, Some(&b))),
                "no session id saved (claude \"x; rm\")",
            ),
            (
                pane_json(0, Some(&b), "", json!({ "ssh": { "argv": [] } })),
                "no ssh command saved (ssh)",
            ),
        ];
        for (pane, why) in rows {
            put(&w, one_window(vec![pane]));
            let lines = go(&w, &["plan", "latest"]).unwrap();
            assert_eq!(lines.lines().next(), Some(format!("s:0.0  fail: {why}").as_str()), "{lines}");
        }
        // the main account with no HOME to find it under
        let mut p = saved_pane(&pane_json(0, Some(&b), "", claude_run(Some(ID), Some(""), Some(&b)))).unwrap();
        assert_eq!(
            pane_fate(&w, &mut p, None, &w.managed(), &[], &mut Vec::new(), "s:0.0".into()),
            Ok(PaneFate::Fail("account gone: no HOME for the main account".into()))
        );
    }

    /// The first line of the plan of a save whose one window holds `pane`.
    fn first_line(w: &Fake, pane: Value) -> String {
        put(w, one_window(vec![pane]));
        let lines = go(w, &["plan", "latest"]).unwrap();
        lines.lines().next().unwrap_or_default().to_string()
    }

    /// The folder each window and pane was made in, in order: the command and its `-c`.
    fn made_in(w: &Fake) -> Vec<(String, String)> {
        let c = |a: &Vec<String>| a.iter().position(|x| x == "-c").map(|i| (a[0].clone(), a[i + 1].clone()));
        writes(w).iter().filter_map(c).collect()
    }

    /// #1691: a conversation resumes in the folder its session started in, the save's `dir`,
    /// where `claude --resume` finds it: that folder and the transcript in it are checked, never
    /// the pane's own `cwd`, which may be null.
    #[test]
    fn a_conversation_resumes_in_the_folder_its_session_started_in() {
        let (_t, w, r) = rig("startdir", &[ID]);
        let (a, b, acct, gone) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"), format!("{r}/gone"));
        let run = |dir: &str| claude_run(Some(ID), Some(&acct), Some(dir));
        let restored = format!("s:0.0  restore: claude 0b5e7c1a ({acct}) in {b}");
        assert_eq!(first_line(&w, pane_json(0, Some(&a), "", run(&b))), restored);
        assert_eq!(first_line(&w, pane_json(0, None, "", run(&b))), restored);
        assert_eq!(
            first_line(&w, pane_json(0, Some(&b), "", run(&gone))),
            format!("s:0.0  fail: folder gone: {gone} (claude 0b5e7c1a ({acct}))")
        );
    }

    /// The transcript of `id` under the config dir `cfg`, in the project dir of `folder`, its
    /// `records` one a line.
    fn transcript(cfg: &str, id: &str, folder: &str, records: &[Value]) {
        let f = crate::data::transcript::transcript_in(Path::new(cfg), id, folder).unwrap();
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, records.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();
    }

    /// #2406: a conversation saved with no start folder resumes in the first `cwd` its
    /// transcript's records hold, and its line says where that folder came from. Red when the
    /// transcript is not read, when its last `cwd` is taken in place of the first (no transcript
    /// of it for `a`), or when the pane's own `cwd`, `a`, stands in.
    #[test]
    fn a_conversation_saved_with_no_start_folder_resumes_where_its_transcript_says() {
        let (_t, w, r) = rig("readdir", &[]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        let records = [
            json!({ "type": "summary" }),
            json!({ "type": "user", "cwd": b }),
            json!({ "type": "user", "cwd": a }),
        ];
        transcript(&acct, ID, &b, &records);
        let pane = pane_json(0, Some(&a), "", claude_run(Some(ID), Some(&acct), None));
        let line = format!("s:0.0  restore: claude 0b5e7c1a ({acct}) in {b}, folder from its transcript");
        assert_eq!(first_line(&w, pane), line);
        let (report, code) = restore(&w, "latest").unwrap();
        assert_eq!(made_in(&w), [("new-session".to_string(), b.clone())]);
        let words = format!(
            "env {STRIPPED} 'CLAUDE_CONFIG_DIR={acct}' 'ANTHROPIC_CONFIG_DIR={}' 'claude' --resume '{ID}'",
            none_of(&w)
        );
        assert_eq!(writes(&w)[0].last(), Some(&entered(&b, &words)));
        let restored = format!("s:0.0  restored: claude 0b5e7c1a ({acct}) in {b}, folder from its transcript\n");
        assert!(report.starts_with(&restored), "{report}");
        assert_eq!(code, 0);
    }

    /// #2406: the save's own start folder wins: the transcript is not read for it. Red when the
    /// transcript's first `cwd`, `a`, is taken over the saved `b`.
    #[test]
    fn a_saved_start_folder_wins_over_the_transcript() {
        let (_t, w, r) = rig("savedwins", &[]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        transcript(&acct, ID, &b, &[json!({ "type": "user", "cwd": a })]);
        assert_eq!(
            first_line(&w, pane_json(0, Some(&a), "", claude_run(Some(ID), Some(&acct), Some(&b)))),
            format!("s:0.0  restore: claude 0b5e7c1a ({acct}) in {b}")
        );
    }

    /// #2406: a conversation with no start folder saved and no transcript to read one from is not
    /// resumed, whatever the pane's own folder: a resume anywhere else does not find it. The
    /// reason names the session and where its transcript was looked for. Red when the pane's own
    /// `cwd` stands in.
    #[test]
    fn a_conversation_with_no_start_folder_and_no_transcript_is_not_resumed() {
        let (_t, w, r) = rig("nodir", &[]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        assert_eq!(
            first_line(&w, pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), None))),
            format!("s:0.0  fail: no start folder for 0b5e7c1a: no transcript under {acct}/projects (claude 0b5e7c1a ({acct}))")
        );
    }

    /// #2406: nor is one whose transcript holds no record with a `cwd`: an empty one, `null` and
    /// a line that is not JSON name no folder. Red when an empty `cwd` counts, or the pane's own
    /// `cwd` stands in.
    #[test]
    fn a_conversation_whose_transcript_names_no_folder_is_not_resumed() {
        let (_t, w, r) = rig("nocwd", &[]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let f = crate::data::transcript::transcript_in(Path::new(&acct), ID, &b).unwrap();
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "{\"type\":\"summary\"}\n{\"cwd\":\"\"}\nnot json\n{\"cwd\":null}\n").unwrap();
        assert_eq!(
            first_line(&w, pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), None))),
            format!(
                "s:0.0  fail: no start folder for 0b5e7c1a: its transcript names no folder in its first 8 MB (claude 0b5e7c1a ({acct}))"
            )
        );
    }

    /// #2406: the transcript is read under the pane's own account: the saved config dir, or
    /// `~/.claude` for an empty one. Each holds a transcript of the session naming another
    /// folder. Red when the saved config dir is not the one read.
    #[test]
    fn the_transcript_is_read_under_the_panes_account() {
        let (t, w, r) = rig("readacct", &[]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        let main = t.0.join(".claude").display().to_string();
        transcript(&main, ID, &a, &[json!({ "cwd": a })]);
        transcript(&acct, ID, &b, &[json!({ "cwd": b })]);
        for (config, shown, dir) in [(acct.as_str(), acct.as_str(), &b), ("", "main", &a)] {
            let pane = pane_json(0, None, "", claude_run(Some(ID), Some(config), None));
            let line = format!("s:0.0  restore: claude 0b5e7c1a ({shown}) in {dir}, folder from its transcript");
            assert_eq!(first_line(&w, pane), line, "{config:?}");
        }
    }

    /// #2406: a conversation saved with no start folder has its account checked before its
    /// transcript is read: one the hooks recorded none for, or one whose folder is gone, fails
    /// for that. `~/.claude` holds a transcript of the session, which neither reads. Red when the
    /// transcript is read before the account is checked.
    #[test]
    fn a_conversation_with_no_start_folder_has_its_account_checked_first() {
        let (t, w, r) = rig("readnoacct", &[]);
        let (b, gone) = (format!("{r}/b"), format!("{r}/gone"));
        let main = t.0.join(".claude").display().to_string();
        transcript(&main, ID, &b, &[json!({ "cwd": b })]);
        let rows = [
            (None, "account unknown (claude 0b5e7c1a)".to_string()),
            (Some(gone.as_str()), format!("account gone: {gone} (claude 0b5e7c1a ({gone}))")),
        ];
        for (config, why) in rows {
            let pane = pane_json(0, Some(&b), "", claude_run(Some(ID), config, None));
            assert_eq!(first_line(&w, pane), format!("s:0.0  fail: {why}"), "{config:?}");
        }
    }

    /// #2406: a pane whose folder came from its transcript says so when a later check fails it
    /// too: a folder that is gone, or a transcript that is not under that folder's project dir.
    /// Red when a failure's line leaves that out.
    #[test]
    fn a_failure_after_the_transcript_was_read_says_where_the_folder_came_from() {
        let (_t, w, r) = rig("readfail", &[]);
        let (a, b, acct, gone) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"), format!("{r}/gone"));
        let pane = || pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), None));
        let read = format!("(claude 0b5e7c1a ({acct})), folder from its transcript");
        transcript(&acct, ID, &b, &[json!({ "cwd": gone })]);
        assert_eq!(first_line(&w, pane()), format!("s:0.0  fail: folder gone: {gone} {read}"));
        transcript(&acct, ID, &b, &[json!({ "cwd": a })]);
        assert_eq!(
            first_line(&w, pane()),
            format!("s:0.0  fail: no transcript of 0b5e7c1a for {a} {read}")
        );
    }

    /// #2718: a conversation whose running cannot be told refuses the restore, and the line names
    /// the pane and its claude before the reason, which says what to do. Before, the line was the
    /// reason alone.
    #[test]
    fn a_conversation_whose_running_cannot_be_told_refuses_the_plan_and_names_its_pane() {
        let (_t, w, r) = rig("untold", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        *w.running_err.borrow_mut() = Some("tmux cut the pane listing three times: run it again".into());
        put(
            &w,
            one_window(vec![pane_json(0, Some(&a), "", claude_run(Some(ID), Some(&acct), Some(&b)))]),
        );
        let why = "s:0.0, claude 0b5e7c1a: whether it runs cannot be told: tmux cut the pane listing three times: run it again";
        assert_eq!(go(&w, &["plan", "latest"]), Err(Fail::Refused(why.into())));
    }

    /// #1691: a shell standing in for a conversation that runs elsewhere starts where the pane
    /// was. The save's start folder, account and transcript are not needed for it, so one with
    /// none of them (one saved while its pane held no `@cockpit_resume_dir`) still gets its shell.
    #[test]
    fn a_conversation_that_runs_elsewhere_needs_only_the_panes_own_folder() {
        let (_t, w, r) = rig("elsewhere", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        *w.running.borrow_mut() = vec![(ID.into(), "%7".into())];
        let shell = format!("s:0.0  already running in %7: claude 0b5e7c1a, a shell in {a}");
        for dir in [None, Some(b.as_str())] {
            let line = first_line(&w, pane_json(0, Some(&a), "", claude_run(Some(ID), None, dir)));
            assert_eq!(line, shell, "{dir:?}");
        }
    }

    /// #1691: a shell standing in never starts in the start folder: with the pane's own folder
    /// gone, the pane fails.
    #[test]
    fn a_conversation_that_runs_elsewhere_fails_in_a_folder_that_is_gone() {
        let (_t, w, r) = rig("elsewherenone", &[ID]);
        let (b, acct, gone) = (format!("{r}/b"), format!("{r}/acct"), format!("{r}/gone"));
        *w.running.borrow_mut() = vec![(ID.into(), "%7".into())];
        let pane = pane_json(0, Some(&gone), "", claude_run(Some(ID), Some(&acct), Some(&b)));
        assert_eq!(
            first_line(&w, pane),
            format!("s:0.0  fail: folder gone: {gone} (claude 0b5e7c1a ({acct}))")
        );
    }

    /// #2689: a shell standing in for a conversation that runs elsewhere, with no folder saved,
    /// starts in your home folder, and its line and the counts say so.
    #[test]
    fn a_conversation_that_runs_elsewhere_gets_its_shell_in_your_home_folder() {
        let (_t, w, r) = rig("elsewherehome", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        *w.running.borrow_mut() = vec![(ID.into(), "%7".into())];
        put(
            &w,
            one_window(vec![pane_json(0, None, "", claude_run(Some(ID), Some(&acct), Some(&b)))]),
        );
        let want = format!(
            "s:0.0  already running in %7: claude 0b5e7c1a, a shell in {r}, in your home folder: none was saved\n\
             restore 0 of 1 panes, 1 already there or running, 0 fail, 1 in your home folder\n"
        );
        assert_eq!(go(&w, &["plan", "latest"]), Ok(want));
    }

    /// #2689: a shell or ssh pane with no folder saved starts in your home folder, and its line
    /// says so right after the folder, before a role's note; the counts name how many do, and a
    /// pane with its folder saved is not one of them.
    #[test]
    fn the_counts_say_how_many_panes_start_in_your_home_folder() {
        let (_t, w, r) = rig("homecounts", &[]);
        let a = format!("{r}/a");
        let ssh = json!({ "ssh": { "argv": ["ssh", "h"] } });
        *w.panes.borrow_mut() = Some(vec![LayoutPane {
            role: "api".into(),
            ..live("t", 0, "w0", true)
        }]);
        put(
            &w,
            one_window(vec![
                pane_json(0, None, "api", Value::Null),
                pane_json(1, None, "", ssh),
                pane_json(2, Some(&a), "", Value::Null),
            ]),
        );
        let want = format!(
            "s:0.0  restore: shell in {r}, in your home folder: none was saved, role \"api\" held by t:0.0, left off\n\
             s:0.1  restore: ssh h in {r}, in your home folder: none was saved\n\
             s:0.2  restore: shell in {a}\n\
             restore 3 of 3 panes, 0 already there or running, 0 fail, 2 in your home folder\n"
        );
        assert_eq!(go(&w, &["plan", "latest"]), Ok(want));
    }

    /// #2689: with no folder saved, a pane starts in your home folder only when HOME is a full
    /// path, by the accounts' own rule; else it fails, saying so.
    #[test]
    fn with_no_folder_saved_and_no_full_path_in_home_the_pane_fails() {
        let (_t, w, _r) = rig("homeless", &[]);
        let why = "no folder was saved, and HOME is not set to a full path";
        for home in [None, Some(""), Some("rel/h")] {
            let mut p = saved_pane(&pane_json(0, None, "", Value::Null)).unwrap();
            assert_eq!(
                pane_fate(&w, &mut p, home, &w.managed(), &[], &mut Vec::new(), "s:0.0".into()),
                Ok(PaneFate::Fail(why.into())),
                "{home:?}"
            );
        }
    }

    /// #2689: your home folder, taken for a pane with no folder saved, is checked as any folder
    /// is: one that is gone fails the pane, and its line says that folder was your home folder.
    #[test]
    fn a_home_folder_that_is_gone_fails_as_any_folder_does() {
        let (_t, w, r) = rig("homegone", &[]);
        let gone = format!("{r}/gone");
        put(&w, one_window(vec![pane_json(0, None, "", Value::Null)]));
        let mut p = plan(&w, "latest").unwrap();
        let pane = &mut p.windows[0].panes[0];
        let fate = pane_fate(&w, pane, Some(gone.as_str()), &w.managed(), &[], &mut Vec::new(), "s:0.0".into());
        assert_eq!(
            fate,
            Ok(PaneFate::Fail(format!("folder gone: {gone}, your home folder: none was saved")))
        );
        pane.fate = fate.unwrap();
        assert_eq!(
            plan_lines(&p).lines().next(),
            Some(format!("s:0.0  fail: folder gone: {gone}, your home folder: none was saved (shell)").as_str())
        );
    }

    /// #2689: a pane in your home folder that fails for another reason than that folder has no
    /// home note: an ssh pane saved with no command, and a split tmux refuses.
    #[test]
    fn a_home_pane_failed_by_another_cause_has_no_home_note() {
        let (_t, w, _r) = rig("homeother", &[]);
        put(&w, one_window(vec![pane_json(0, None, "", json!({ "ssh": { "argv": [] } }))]));
        let p = plan(&w, "latest").unwrap();
        assert!(p.windows[0].panes[0].home, "{p:?}");
        assert_eq!(plan_lines(&p).lines().next(), Some("s:0.0  fail: no ssh command saved (ssh)"));
        w.fail_on.borrow_mut().push(("split-window".into(), "split-window refused".into()));
        put(
            &w,
            one_window(vec![pane_json(0, None, "", Value::Null), pane_json(1, None, "", Value::Null)]),
        );
        let (report, _) = restore(&w, "latest").unwrap();
        assert_eq!(
            report.lines().nth(1),
            Some("s:0.1  failed: tmux: split-window refused (shell)"),
            "{report}"
        );
    }

    /// #1691: by its fate, a pane is made in its start folder (a conversation resumed) or in its
    /// own (a shell standing in for one this restore started), by each of the three commands
    /// that make a pane.
    #[test]
    fn each_pane_is_made_in_the_folder_its_fate_starts_in() {
        let (_t, w, r) = rig("madein", &[ID, ID2, ID3]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        let pane = |k: u32, id: &str| pane_json(k, Some(&a), "", claude_run(Some(id), Some(&acct), Some(&b)));
        let win = |k: u32, panes: Vec<Value>| json!({ "index": k, "name": "w", "auto_name": true, "layout": LAY2, "panes": panes });
        put(
            &w,
            json!([
                { "name": "s", "windows": [win(0, vec![pane(0, ID), pane(1, ID2), pane(2, ID)])] },
                { "name": "t", "windows": [
                    win(0, vec![pane(0, ID)]), win(1, vec![pane(0, ID3)]), win(2, vec![pane(0, ID)]) ] }
            ]),
        );
        let (report, code) = restore(&w, "latest").unwrap();
        let want = [
            ("new-session", &b),
            ("split-window", &b),
            ("split-window", &a),
            ("new-session", &a),
            ("new-window", &b),
            ("new-window", &a),
        ];
        assert_eq!(made_in(&w), want.map(|(cmd, dir)| (cmd.to_string(), dir.clone())));
        let restored = format!("s:0.0  restored: claude 0b5e7c1a ({acct}) in {b}\n");
        assert!(report.starts_with(&restored), "{report}");
        let stands_in = format!("\ns:0.2  already running in s:0.0: claude 0b5e7c1a, a shell in {a}\n");
        assert!(report.contains(&stands_in), "{report}");
        assert_eq!(code, 0);
    }

    /// #1691: a window made again from its next pane starts in that pane's folder, not in the
    /// start folder of the Claude that ended.
    #[test]
    fn a_window_made_again_starts_in_its_next_panes_folder() {
        let (_t, w, r) = rig("againdir", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        w.session_of.borrow_mut().push(("%1".into(), Ok(None)));
        put(
            &w,
            one_window(vec![
                pane_json(0, Some(&a), "", claude_run(Some(ID), Some(&acct), Some(&b))),
                pane_json(1, Some(&a), "", Value::Null),
            ]),
        );
        let (_, code) = restore(&w, "latest").unwrap();
        let want = [("new-session", &b), ("new-session", &a)];
        assert_eq!(made_in(&w), want.map(|(cmd, dir)| (cmd.to_string(), dir.clone())));
        assert_eq!(code, 3);
    }

    /// #1691: a Claude pane's line names the flags a restore passes again, after its account, on
    /// a line that restores it and on one that fails. Each is one word there: quoted when it
    /// holds a space or is empty.
    #[test]
    fn a_claude_line_names_the_flags_it_passes_again() {
        let (t, w, r) = rig("passflags", &[ID]);
        std::fs::create_dir(t.0.join("a b")).unwrap();
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let args = json!(["--add-dir", format!("{r}/a b"), "--tools", "", "--fallback-model", "sonnet"]);
        let words = format!("--add-dir \"{r}/a b\" --tools \"\" --fallback-model sonnet");
        let run = |config: Option<&str>| with_flags(claude_run(Some(ID), config, Some(&b)), args.clone(), json!([]));
        let line = first_line(&w, pane_json(0, Some(&b), "", run(Some(acct.as_str()))));
        assert_eq!(line, format!("s:0.0  restore: claude 0b5e7c1a ({acct}) {words} in {b}"));
        let line = first_line(&w, pane_json(0, Some(&b), "", run(None)));
        assert_eq!(line, format!("s:0.0  fail: account unknown (claude 0b5e7c1a {words})"));
    }

    /// #1691: a Claude pane's line names what the save left out of its launch, which the restore
    /// does not pass: a flag dropped with a note, a bypass of the permissions.
    #[test]
    fn a_claude_line_names_what_the_save_left_out() {
        let (_t, w, r) = rig("leftnotes", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let notes = json!(["--effort", "bypassPermissions"]);
        let run = with_flags(claude_run(Some(ID), Some(&acct), Some(&b)), json!([]), notes);
        let line = first_line(&w, pane_json(0, Some(&b), "", run));
        assert_eq!(
            line,
            format!("s:0.0  restore: claude 0b5e7c1a ({acct}) in {b}, without --effort and bypassPermissions")
        );
    }

    /// #2008: JSON typed as a value, alone or as the value of a `--flag=value`, is kept as typed
    /// and can hold a token, so a line that restores its pane or fails it shows it as `{...}`.
    #[test]
    fn a_claude_line_shows_a_json_value_as_dots() {
        let (_t, w, r) = rig("jsonline", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let mcp = r#"{"mcpServers":{"zz2008marker":{"command":"x"}}}"#;
        let settings = r#"{"env":{"TOKEN":"zz2008marker"}}"#;
        let args = json!(["--mcp-config", mcp, "--add-dir", r, format!("--settings={settings}")]);
        let words = format!("--mcp-config {{...}} --add-dir {r} --settings={{...}}");
        let run = |config: Option<&str>| with_flags(claude_run(Some(ID), config, Some(&b)), args.clone(), json!([]));
        let line = first_line(&w, pane_json(0, Some(&b), "", run(Some(acct.as_str()))));
        assert_eq!(line, format!("s:0.0  restore: claude 0b5e7c1a ({acct}) {words} in {b}"));
        let line = first_line(&w, pane_json(0, Some(&b), "", run(None)));
        assert_eq!(line, format!("s:0.0  fail: account unknown (claude 0b5e7c1a {words})"));
    }

    /// #1691: the restore passes the saved flags to the resumed Claude, each one quoted word, the
    /// empty one that turns its tools off included, and a flag written again before each value
    /// after the first, as a save writes it (#1980). JSON typed as a value is one quoted word too,
    /// and its line shows it as `{...}` (#2008).
    #[test]
    fn a_restore_passes_the_saved_flags_again() {
        let (t, w, r) = rig("flagsagain", &[ID]);
        std::fs::create_dir(t.0.join("a b")).unwrap();
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let json = r#"{"k":"it's"}"#;
        let args = json!(["--add-dir", format!("{r}/a b"), "--add-dir", r, "--mcp-config", json, "--tools", ""]);
        let run = with_flags(claude_run(Some(ID), Some(&acct), Some(&b)), args, json!([]));
        put(&w, one_window(vec![pane_json(0, Some(&b), "", run)]));
        let (report, _) = restore(&w, "latest").unwrap();
        let flags = format!(r#"'--add-dir' '{r}/a b' '--add-dir' '{r}' '--mcp-config' '{{"k":"it'\''s"}}' '--tools' ''"#);
        assert_eq!(
            writes(&w)[0].last().map(String::as_str),
            Some(
                entered(
                    &b,
                    &format!(
                        "env {STRIPPED} 'CLAUDE_CONFIG_DIR={acct}' 'ANTHROPIC_CONFIG_DIR={}' 'claude' {flags} --resume '{ID}'",
                        none_of(&w)
                    )
                )
                .as_str()
            )
        );
        let line = format!(
            "s:0.0  restored: claude 0b5e7c1a ({acct}) --add-dir \"{r}/a b\" --add-dir {r} --mcp-config {{...}} --tools \"\" in {b}\n"
        );
        assert!(report.starts_with(&line), "{report}");
    }

    /// The plan's first line for a pane that resumes [`ID`] under `acct` in `b`, with the saved
    /// flags `args`, cut before what the pane runs.
    fn flags_line(w: &Fake, r: &str, args: &Value) -> String {
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let run = with_flags(claude_run(Some(ID), Some(&acct), Some(&b)), args.clone(), json!([]));
        let line = first_line(w, pane_json(0, Some(&b), "", run));
        line.split("claude 0b5e7c1a").next().unwrap_or_default().to_string()
    }

    /// #2612: a claude pane is not restored while the state folder's anthropic-none holds a file:
    /// its claude would read Anthropic profiles from there. The pane fails with that reason, and
    /// no claude starts.
    #[test]
    fn a_claude_pane_fails_with_the_reason_when_anthropic_none_holds_a_file() {
        use std::os::unix::fs::DirBuilderExt;
        let (_t, w, r) = rig("nonefull", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let none = w.home.join(".local/state/tmux-cockpit/anthropic-none");
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&none).unwrap();
        std::fs::write(none.join("planted"), "").unwrap();
        let why = format!(
            "{} is not empty, so an Anthropic profile could be read from it",
            crate::store::shown(&none)
        );
        let run = claude_run(Some(ID), Some(&acct), Some(&b));
        let mut pane = saved_pane(&pane_json(0, Some(&b), "", run.clone())).unwrap();
        pane.fate = PaneFate::Restore {
            role_held_by: None,
            folder: b.clone(),
        };
        assert_eq!(command_of(&w, &pane), Err(why.clone()));
        put(&w, one_window(vec![pane_json(0, Some(&b), "", run)]));
        let (report, _) = restore(&w, "latest").unwrap();
        assert!(report.contains(&why), "{report}");
        let started = writes(&w).iter().flatten().any(|a| a.contains("--resume"));
        assert!(!started, "no claude starts: {:?}", writes(&w));
    }

    /// #1691: a pane whose save has a reason in place of its flags fails with that reason, and no
    /// Claude is started without them. It started nothing, so a later pane of the same
    /// conversation does.
    #[test]
    fn a_pane_whose_flags_were_not_kept_fails_with_the_saved_reason() {
        let (_t, w, r) = rig("faultflags", &[ID]);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let run = || claude_run(Some(ID), Some(&acct), Some(&b));
        let fault = || pane_json(0, Some(&b), "", with_fault(run(), "its flags could not be read"));
        let why = format!("its flags could not be read (claude 0b5e7c1a ({acct}))");
        assert_eq!(first_line(&w, fault()), format!("s:0.0  fail: {why}"));
        let (report, code) = restore(&w, "latest").unwrap();
        assert!(report.starts_with(&format!("s:0.0  failed: {why}\n")), "{report}");
        assert_eq!((writes(&w), code), (Vec::new(), 4));
        // no command is made without the flags, whatever the plan said
        let mut pane = saved_pane(&fault()).unwrap();
        pane.fate = PaneFate::Restore {
            role_held_by: None,
            folder: b.clone(),
        };
        assert_eq!(command_of(&w, &pane), Err("its flags could not be read".into()));
        put(&w, one_window(vec![fault(), pane_json(1, Some(&b), "", run())]));
        let lines = go(&w, &["plan", "latest"]).unwrap();
        let second = format!("\ns:0.1  restore: claude 0b5e7c1a ({acct}) in {b}\n");
        assert!(lines.contains(&second), "{lines}");
    }

    /// #1691: a save edited by hand adds no option, bypass or prompt to what Claude is started
    /// with: flags that a save would not keep just so fail their pane. So do two values after one
    /// flag word, which a save writes with the flag again before the second (#1980).
    #[test]
    fn flags_a_save_would_not_keep_just_so_fail_their_pane() {
        let (_t, w, r) = rig("edited", &[ID]);
        let a = format!("{r}/a");
        let rows = [
            json!(["--dangerously-skip-permissions"]),
            json!(["--add-dir", a, "--permission-mode", "bypassPermissions"]),
            json!(["--allow-dangerously-skip-permissions"]),
            json!(["fix the login bug"]),
            json!(["--add-dir", a, "fix the login bug"]),
            json!(["--tools", "Edit", "fix the login bug"]),
            json!(["--tools", "Edit", "Bash"]),
            json!(["--add-dir", a, a]),
            json!(["--model", "opus"]),
            json!(["--add-dir", a, "--resume"]),
            json!(["--add-dir", a, "-p"]),
            json!(["--effort", "high"]),
            json!(["--add-dir", a, "--debug=x"]),
            json!(["--add-dir", a, "--verbose"]),
            json!(["--restricted"]),
            json!(["--add-dir", a, "--new-in-2027"]),
            json!(["--add-dir", a, "- fix the login bug"]),
            json!(["--add-dir", a, "--", "fix the login bug"]),
            json!(["--mcp-config", "{}", "{}"]),
            json!(["--strict-mcp-config"]),
            json!(["--add-dir", "a"]),
            json!(["--add-dir"]),
        ];
        for args in rows {
            let want = "s:0.0  fail: its saved flags are not ones a save keeps (";
            assert_eq!(flags_line(&w, &r, &args), want, "{args}");
        }
        // JSON typed as a value is kept as a save keeps it (#2008)
        for args in [json!(["--add-dir", a]), json!(["--mcp-config", "{}", "--settings", "{}"])] {
            assert_eq!(flags_line(&w, &r, &args), "s:0.0  restore: ", "{args}");
        }
    }

    /// #1691: each path that a flag was given, in each use of it, must be there: a folder for
    /// `--add-dir`, a file for `--mcp-config` and `--settings`, anything for `--plugin-dir`.
    /// The reason names the flag and the path. JSON typed as a value is no path, and nothing is
    /// looked up for it (#2008).
    #[test]
    fn a_flag_whose_path_is_gone_fails_its_pane() {
        let (t, w, r) = rig("gonepath", &[ID]);
        let (dir, file, gone) = (format!("{r}/a"), format!("{r}/f.json"), format!("{r}/gone"));
        std::fs::write(t.0.join("f.json"), "{}").unwrap();
        let rows = [
            (json!(["--add-dir", gone]), format!("--add-dir {gone}: no folder there")),
            (json!(["--add-dir", file]), format!("--add-dir {file}: no folder there")),
            (
                json!(["--add-dir", dir, "--add-dir", gone]),
                format!("--add-dir {gone}: no folder there"),
            ),
            (json!([format!("--add-dir={gone}")]), format!("--add-dir {gone}: no folder there")),
            (json!(["--mcp-config", gone]), format!("--mcp-config {gone}: no file there")),
            (json!(["--mcp-config", dir]), format!("--mcp-config {dir}: no file there")),
            (
                json!(["--mcp-config", file, "--mcp-config", gone]),
                format!("--mcp-config {gone}: no file there"),
            ),
            (json!(["--settings", gone]), format!("--settings {gone}: no file there")),
            (json!(["--settings", dir]), format!("--settings {dir}: no file there")),
            (json!(["--plugin-dir", gone]), format!("--plugin-dir {gone}: nothing there")),
        ];
        for (args, why) in rows {
            assert_eq!(flags_line(&w, &r, &args), format!("s:0.0  fail: {why} ("), "{args}");
        }
        for args in [
            json!(["--add-dir", dir, "--add-dir", dir, "--settings", file]),
            json!(["--mcp-config", file, "--mcp-config", file]),
            json!(["--plugin-dir", dir, "--plugin-dir", file]),
            json!(["--mcp-config", "{}", "--mcp-config", file, "--mcp-config", "{}", "--settings", "{}"]),
        ] {
            assert_eq!(flags_line(&w, &r, &args), "s:0.0  restore: ", "{args}");
        }
    }

    /// #1691: a `--settings` file that turns on bypassPermissions fails its pane, as the restore
    /// passes no bypass again, and so does one that cannot be read as JSON, or is over 2 MiB: it
    /// could turn it on. A link counts as the file it leads to.
    #[test]
    fn a_settings_file_that_could_turn_on_the_bypass_fails_its_pane() {
        let (t, w, r) = rig("settings", &[ID]);
        let path = |name: &str| format!("{r}/{name}");
        let line = |args: Value| flags_line(&w, &r, &args);
        let on = r#"{"permissions":{"defaultMode":"bypassPermissions"}}"#;
        let off = r#"{"permissions":{"defaultMode":"default","deny":["Bash"]}}"#;
        let sized = |len: usize| format!("{{}}{}", " ".repeat(len - 2)).into_bytes();
        let files: [(&str, Vec<u8>); 6] = [
            ("on", on.into()),
            ("off", off.into()),
            ("text", "bypass".into()),
            ("bytes", vec![b'"', 0xff, b'"']),
            ("most", sized(2 << 20)),
            ("over", sized((2 << 20) + 1)),
        ];
        for (name, body) in files {
            std::fs::write(t.0.join(name), body).unwrap();
        }
        for (link, to) in [("to-on", "on"), ("to-off", "off"), ("to-none", "none")] {
            std::os::unix::fs::symlink(t.0.join(to), t.0.join(link)).unwrap();
        }
        for name in ["off", "most", "to-off"] {
            assert_eq!(line(json!(["--settings", path(name)])), "s:0.0  restore: ", "{name}");
        }
        for name in ["on", "to-on"] {
            let at = path(name);
            let want = format!("s:0.0  fail: --settings {at}: it turns on bypassPermissions (");
            assert_eq!(line(json!(["--settings", at])), want);
            assert_eq!(line(json!([format!("--settings={}", path("off")), "--settings", at])), want);
        }
        for (name, why) in [("text", "not JSON: "), ("bytes", ""), ("over", "not a small regular file (")] {
            let at = path(name);
            let want = format!("s:0.0  fail: --settings {at}: cannot tell which mode it sets: {why}");
            let got = line(json!(["--settings", at]));
            assert!(got.starts_with(&want), "{got}");
        }
        let at = path("to-none");
        let want = format!("s:0.0  fail: --settings {at}: no file there (");
        assert_eq!(line(json!(["--settings", at])), want);
    }

    /// #1691: a `--settings` file that sets a permission mode other than `default` or `manual`
    /// fails its pane. The reason names the flag and the path, never the mode, as the test is the
    /// one for JSON typed as the value (#2008). A `defaultMode` that is no string fails it too. A
    /// file that sets none passes, as does JSON that is not an object.
    #[test]
    fn a_settings_file_that_sets_another_mode_fails_its_pane() {
        let (t, w, r) = rig("modes", &[ID]);
        let at = format!("{r}/s.json");
        let line = |body: &str| {
            std::fs::write(t.0.join("s.json"), body).unwrap();
            flags_line(&w, &r, &json!(["--settings", at]))
        };
        let with = |mode: Value| line(&json!({ "permissions": { "defaultMode": mode } }).to_string());
        let fail = |why: &str| format!("s:0.0  fail: --settings {at}: {why} (");
        for mode in ["default", "manual"] {
            assert_eq!(with(json!(mode)), "s:0.0  restore: ", "{mode}");
        }
        for body in [
            "{}",
            r#"{"permissions":{"deny":["Bash"]}}"#,
            r#"{"permissions":"plan"}"#,
            r#"{"defaultMode":"plan"}"#,
            r#"["permissions"]"#,
            r#""bypassPermissions""#,
            "null",
            "1",
        ] {
            assert_eq!(line(body), "s:0.0  restore: ", "{body}");
        }
        for mode in ["plan", "acceptEdits", "auto", "dontAsk", "Default", "", "no such mode", "e\u{301}"] {
            assert_eq!(with(json!(mode)), fail("its defaultMode is not default or manual"), "{mode}");
        }
        assert_eq!(with(json!("bypassPermissions")), fail("it turns on bypassPermissions"));
        for mode in [Value::Null, json!(1), json!(true), json!(["manual"]), json!({})] {
            assert_eq!(with(mode.clone()), fail("its defaultMode is no mode name"), "{mode}");
        }
    }

    /// #2008: JSON typed as the value of `--settings` is tested as a settings file is: one that
    /// turns on bypassPermissions, sets another mode or is no JSON fails its pane. The reason names
    /// the flag, never the JSON or the mode it sets. A file that turns it on still fails.
    #[test]
    fn json_typed_for_settings_is_tested_as_a_settings_file_is() {
        let (t, w, r) = rig("jsonsettings", &[ID]);
        let on = r#"{"permissions":{"defaultMode":"bypassPermissions"},"env":{"T":"zz2008marker"}}"#;
        std::fs::write(t.0.join("on.json"), on).unwrap();
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let line = |args: Value| {
            let run = with_flags(claude_run(Some(ID), Some(&acct), Some(&b)), args, json!([]));
            first_line(&w, pane_json(0, Some(&b), "", run))
        };
        let fail = |why: &str| format!("s:0.0  fail: --settings: {why} (claude 0b5e7c1a ({acct}) --settings {{...}})");
        assert_eq!(line(json!(["--settings", on])), fail("it turns on bypassPermissions"));
        let other = r#"{"permissions":{"defaultMode":"zz2008marker"}}"#;
        assert_eq!(line(json!(["--settings", other])), fail("its defaultMode is not default or manual"));
        let odd = r#"{"permissions":{"defaultMode":["zz2008marker"]}}"#;
        assert_eq!(line(json!(["--settings", odd])), fail("its defaultMode is no mode name"));
        let broken = line(json!(["--settings", "{zz2008marker"]));
        assert!(
            broken.starts_with("s:0.0  fail: --settings: cannot tell which mode it sets: not JSON: "),
            "{broken}"
        );
        assert!(!broken.contains("zz2008marker"), "{broken}");
        let eq = line(json!([format!("--settings={on}")]));
        let want = format!("s:0.0  fail: --settings: it turns on bypassPermissions (claude 0b5e7c1a ({acct}) --settings={{...}})");
        assert_eq!(eq, want);
        let manual = r#"{"permissions":{"defaultMode":"manual","deny":["Bash"]},"env":{"T":"zz2008marker"}}"#;
        let restore = format!("s:0.0  restore: claude 0b5e7c1a ({acct}) --settings {{...}} in {b}");
        assert_eq!(line(json!(["--settings", manual])), restore);
        let file = format!("{r}/on.json");
        let want = format!("s:0.0  fail: --settings {file}: it turns on bypassPermissions (");
        assert_eq!(flags_line(&w, &r, &json!(["--settings", file])), want);
    }

    /// #2606: a `--settings` file, or JSON typed as its value, that sets apiKeyHelper fails its pane,
    /// as the helper's key would outrank the account's sign-in. The reason never holds the JSON. So
    /// does a drop-in in the managed settings' folder the world names.
    #[test]
    fn settings_that_set_an_api_key_helper_fail_the_pane() {
        let (t, w, r) = rig("helpersettings", &[ID]);
        let helper = r#"{"apiKeyHelper":"zz2606marker"}"#;
        std::fs::write(t.0.join("h.json"), helper).unwrap();
        let file = format!("{r}/h.json");
        let why = "it sets apiKeyHelper, whose key outranks the account's sign-in";
        let want = format!("s:0.0  fail: --settings {file}: {why} (");
        assert_eq!(flags_line(&w, &r, &json!(["--settings", file])), want);
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let run = with_flags(
            claude_run(Some(ID), Some(&acct), Some(&b)),
            json!(["--settings", helper]),
            json!([]),
        );
        let want = format!("s:0.0  fail: --settings: {why} (claude 0b5e7c1a ({acct}) --settings {{...}})");
        assert_eq!(first_line(&w, pane_json(0, Some(&b), "", run)), want);
        let part = t.0.join("managed/managed-settings.d/50-auth.json");
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, helper).unwrap();
        let shown = crate::store::shown(&part);
        let want = format!("s:0.0  fail: {shown} sets apiKeyHelper, whose key outranks the account's sign-in (");
        let line = first_line(&w, pane_json(0, Some(&b), "", claude_run(Some(ID), Some(&acct), Some(&b))));
        assert!(line.starts_with(&want), "{line}");
    }

    /// #1691: a shell standing in for a conversation that runs, and a window that is there, use
    /// none of the saved flags, so neither a gone path nor a saved reason fails them.
    #[test]
    fn a_pane_that_resumes_nothing_checks_no_flags() {
        let (_t, w, r) = rig("runflags", &[ID]);
        let (a, b, acct) = (format!("{r}/a"), format!("{r}/b"), format!("{r}/acct"));
        let run = || claude_run(Some(ID), Some(&acct), Some(&b));
        let gone = json!(["--add-dir", format!("{r}/gone")]);
        let runs = [with_flags(run(), gone, json!([])), with_fault(run(), "why")];
        *w.running.borrow_mut() = vec![(ID.into(), "%7".into())];
        for run in &runs {
            let line = first_line(&w, pane_json(0, Some(&a), "", run.clone()));
            assert_eq!(line, format!("s:0.0  already running in %7: claude 0b5e7c1a, a shell in {a}"));
        }
        w.running.borrow_mut().clear();
        *w.panes.borrow_mut() = Some(vec![live("s", 0, "w0", true)]);
        for run in runs {
            let line = first_line(&w, pane_json(0, Some(&a), "", run));
            assert_eq!(line, "s:0.0  already there, no claude 0b5e7c1a in it");
        }
    }

    /// #1691: a newline in a saved flag, note or reason is shown escaped, once, and so is a
    /// character that reorders text: one pane stays one line in the plan, the report and
    /// `last-restore.txt`.
    #[test]
    fn a_newline_in_a_flag_a_note_or_a_reason_stays_on_its_line() {
        let (t, w, r) = rig("newline", &[ID, ID2, ID3]);
        std::fs::create_dir(t.0.join("n\nl")).unwrap();
        let (b, acct) = (format!("{r}/b"), format!("{r}/acct"));
        let run = |id: &str| claude_run(Some(id), Some(&acct), Some(&b));
        let there = with_flags(run(ID), json!(["--add-dir", format!("{r}/n\nl")]), json!(["x\ny"]));
        let fault = with_fault(run(ID2), "--add-dir ../x\ny\u{202e}z: not an absolute path");
        let gone = with_flags(run(ID3), json!(["--add-dir", format!("{r}/g\ny")]), json!([]));
        let pane = |k: u32, run: Value| pane_json(k, Some(&b), "", run);
        put(&w, one_window(vec![pane(0, there), pane(1, fault), pane(2, gone)]));
        let text = |restore: &str, fail: &str| {
            format!(
                "s:0.0  {restore}: claude 0b5e7c1a ({acct}) --add-dir \"{r}/n\\nl\" in {b}, without x\\ny\n\
                 s:0.1  {fail}: --add-dir ../x\\ny\\u{{202e}}z: not an absolute path (claude 1c2d3e4f ({acct}))\n\
                 s:0.2  {fail}: --add-dir {r}/g\\ny: no folder there (claude 2d3e4f50 ({acct}) --add-dir \"{r}/g\\ny\")\n\
                 s:0    layout from the save, 1 of 3 panes\n\
                 {restore} 1 of 3 panes, 0 already there or running, 2 {fail}\n"
            )
        };
        assert_eq!(go(&w, &["plan", "latest"]), Ok(text("restore", "fail")));
        let (report, _) = restore(&w, "latest").unwrap();
        assert_eq!(report, text("restored", "failed"));
        assert_eq!(
            std::fs::read_to_string(w.dir().join("last-restore.txt")).unwrap(),
            format!("restore of 1795951160000-manual.json\n{report}")
        );
    }

    /// #1823: a newline or a tab in an ssh word is shown escaped, in quotes: one pane stays one
    /// line in the plan and the report, on a line that restores it and on one that fails.
    #[test]
    fn a_newline_or_a_tab_in_an_ssh_word_stays_on_its_line() {
        let (_t, w, r) = rig("sshwords", &[]);
        let (a, gone) = (format!("{r}/a"), format!("{r}/gone"));
        let ssh = |word: &str| json!({ "ssh": { "argv": ["ssh", "u@h", word] } });
        let lines = pane_json(0, Some(&a), "", ssh("x\nrestored 9 of 9 panes, y"));
        put(&w, one_window(vec![lines, pane_json(1, Some(&gone), "", ssh("x\ty"))]));
        let text = |restore: &str, fail: &str| {
            format!(
                "s:0.0  {restore}: ssh u@h \"x\\nrestored 9 of 9 panes, y\" in {a}\n\
                 s:0.1  {fail}: folder gone: {gone} (ssh u@h \"x\\ty\")\n\
                 s:0    layout from the save, 1 of 2 panes\n\
                 {restore} 1 of 2 panes, 0 already there or running, 1 {fail}\n"
            )
        };
        assert_eq!(go(&w, &["plan", "latest"]), Ok(text("restore", "fail")));
        assert_eq!(restore(&w, "latest").unwrap().0, text("restored", "failed"));
    }

    /// #1828: a newline in a session name, a folder, an account, a session id or tmux's words is
    /// shown escaped: each pane and each note stays one line in the plan and the report, and the
    /// progress line stays one too. So is U+2028 or U+2029 in tmux's words (#1841).
    #[test]
    fn a_newline_in_a_name_stays_on_its_line() {
        let (t, w, r) = rig("names", &[]);
        let (dir, acct) = (format!("{r}/n\nl"), format!("{r}/ac\nct"));
        std::fs::create_dir(&dir).unwrap();
        let f = crate::data::transcript::transcript_in(&t.0.join("ac\nct"), ID, &dir).unwrap();
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "").unwrap();
        *w.panes.borrow_mut() = Some(vec![LayoutPane {
            role: "api".into(),
            ..live("t\nu", 0, "w0", true)
        }]);
        w.fail_on
            .borrow_mut()
            .push(("select-layout".into(), "bad\nlay\u{2028}o\u{2029}ut".into()));
        let claude =
            |k: u32, role: &str, id: &str, config: Option<&str>| pane_json(k, Some(&dir), role, claude_run(Some(id), config, Some(&dir)));
        let window = |panes: Vec<Value>| json!([{ "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": panes }]);
        let added = vec![
            claude(0, "api", ID, Some(acct.as_str())),
            claude(1, "", ID, Some(acct.as_str())),
            claude(2, "", "x\ny", Some(acct.as_str())),
            claude(3, "", "x\ny", None),
        ];
        put(
            &w,
            json!([
                { "name": "s\nrestored 9 of 9 panes, y", "windows": window(added) },
                { "name": "t\nu", "windows": window(vec![claude(0, "", "x\ny", None)]) }
            ]),
        );
        let (s, u, x) = (r#""s\nrestored 9 of 9 panes, y""#, r#""t\nu""#, r#""x\ny""#);
        let text = |restore: &str, fail: &str, note: &str| {
            format!(
                "{s}:0.0  {restore}: claude 0b5e7c1a (\"{r}/ac\\nct\") in \"{r}/n\\nl\", role \"api\" held by {u}:0.0, left off\n\
                 {s}:0.1  already running in {s}:0.0: claude 0b5e7c1a, a shell in \"{r}/n\\nl\"\n\
                 {s}:0.2  {fail}: no session id saved (claude {x} (\"{r}/ac\\nct\"))\n\
                 {s}:0.3  {fail}: no session id saved (claude {x})\n\
                 {u}:0.0  already there, no claude {x} in it\n\
                 {s}:0    layout from the save, 2 of 4 panes\n\
                 {note}{restore} 1 of 5 panes, 2 already there or running, 2 {fail}\n"
            )
        };
        assert_eq!(go(&w, &["plan", "latest"]), Ok(text("restore", "fail", "")));
        let said = "tmux: bad\\nlay\\u{2028}o\\u{2029}ut";
        let note = format!("{s}:0    not rebalanced after pane {s}:0.1: {said}\n{s}:0    layout not applied: {said}\n");
        assert_eq!(restore(&w, "latest").unwrap().0, text("restored", "failed", &note));
        assert_eq!(*w.progress.borrow(), [format!("starting Claude 1 of 1: {s}:0.0")]);
    }

    /// #1840: a combining mark that Unicode lists as Grapheme_Extend (a separate accent, a Hebrew
    /// point, a Thai vowel sign) shows as it is, unless it starts its word. Any other mark, such as
    /// U+093E, shows as it is there too. What breaks or reorders a line is still escaped.
    #[test]
    fn a_combining_mark_shows_as_it_is() {
        let (_t, w, r) = rig("marks", &[]);
        let (s, dir, word) = ("cafe\u{301}", format!("{r}/\u{5e9}\u{5b8}"), "\u{e01}\u{e34}");
        std::fs::create_dir(&dir).unwrap();
        let pane = pane_json(0, Some(&dir), "", json!({ "ssh": { "argv": ["ssh", "u@h", word] } }));
        let window = json!({ "index": 0, "name": "w0", "auto_name": true, "layout": LAY2, "panes": [pane] });
        put(&w, json!([{ "name": s, "windows": [window] }]));
        let want = format!(
            "{s}:0.0  restore: ssh u@h {word} in {dir}\n\
             restore 1 of 1 panes, 0 already there or running, 0 fail\n"
        );
        assert_eq!(go(&w, &["plan", "latest"]), Ok(want));
        let words = [
            ("e\u{301} x", "\"e\u{301} x\""),
            ("e\u{301}\n", "\"e\u{301}\\n\""),
            ("e\u{301}\t", "\"e\u{301}\\t\""),
            ("e\u{301}\u{202e}", "\"e\u{301}\\u{202e}\""),
            ("e\u{301}\u{2028}", "\"e\u{301}\\u{2028}\""),
            ("e\u{301}\u{2029}", "\"e\u{301}\\u{2029}\""),
            ("\u{301}e", r#""\u{301}e""#),
            ("\u{93e}e", "\u{93e}e"),
            ("it's", "it's"),
            (r#"\'""#, r#""\\'\"""#),
        ];
        for (word, shown) in words {
            assert_eq!(flag_word(word), shown);
        }
    }

    /// #1841: text that is always in quotes shows a combining mark as it is too: the session to
    /// attach to, a role, a window's name, a saved layout and tmux's answer.
    #[test]
    fn a_combining_mark_in_quotes_shows_as_it_is() {
        let (_t, w, r) = rig("quotedmarks", &[]);
        let (a, b) = (format!("{r}/a"), format!("{r}/b"));
        let pane = |k: u32, cwd: &str, role: &str| pane_json(k, Some(cwd), role, Value::Null);
        let session = |name: &str, index: u32, layout: &str, panes: Vec<Value>| {
            let window = json!({ "index": index, "name": "w", "auto_name": false, "layout": layout, "panes": panes });
            json!({ "name": name, "windows": [window] })
        };
        *w.action.borrow_mut() = Some(format!("{r}/act"));
        *w.panes.borrow_mut() = Some(vec![LayoutPane {
            role: "r\u{301}".into(),
            ..live("s\u{301}", 3, "h\u{301}", false)
        }]);
        w.fail_on.borrow_mut().push(("set -p".into(), "no".into()));
        put(
            &w,
            json!([
                session("g\u{301}", 0, LAY2, vec![pane(0, &format!("{r}/gone"), "")]),
                session(
                    "s\u{301}",
                    3,
                    LAY2,
                    vec![pane(0, &a, "r\u{301}"), pane(1, &b, ""), pane(2, &a, "q\u{301}")]
                ),
                session("no", 0, "l\u{301}", vec![pane(0, &a, ""), pane(1, &a, "")]),
            ]),
        );
        let (report, _) = restore(&w, "latest").unwrap();
        for want in [
            "role \"r\u{301}\" held by ",
            "index 3 held by \"h\u{301}\"\n",
            "role \"q\u{301}\" not set on %",
            "the saved layout \"l\u{301}\" gives none\n",
            "the save's first session \"g\u{301}\" is not there",
            "the session to attach to is \"s\u{301}\"\n",
        ] {
            assert!(report.contains(want), "{want}\n{report}");
        }
    }
}
