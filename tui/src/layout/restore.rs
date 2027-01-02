//! `cockpit-tui layout plan|restore <save>` (#1691): what a restore of a save would do on the
//! live server, per window and per pane, adding only what is missing, and the restore that does
//! it. docs/layouts.md, "Layout saves".
use crate::branch::{FolderFault, folder_fault};
use crate::data::accounts::MAIN;
use crate::data::numbers::Numbers;
use crate::data::{LayoutPane, Reread, Runs, Unlisted, WriteError, cut_words};
use crate::refused::Refused;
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
    /// An agent set `role`. A save from before #3064 does not say, and its name is the user's.
    pub role_agent: bool,
    /// The saved description by its one rule ([`described`](crate::name::described)), as anyone can edit
    /// a save. None for one that breaks it.
    pub desc: Option<String>,
    /// The numbers saved with it, by their own rule
    pub numbers: Option<Numbers>,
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
    /// Made, running what it ran; `role_held_by` is the live pane of its project that holds its role already.
    Restore { role_held_by: Option<String>, folder: String },
    /// Its conversation runs in the pane `at` already, or in one this restore starts first: made
    /// as a shell.
    Running { at: String, folder: String },
    /// Not made, for this reason.
    Fail(String),
    /// In a window that is there; `missing` is the session id (8 chars) of its Claude Code that
    /// the live window does not hold.
    There { missing: Option<String> },
    /// In a window that is there, its Claude Code, session id `id` (8 chars), run by the claude of live pane
    /// `at`: by its argv, as its pane holds no session id yet ([`super::unmarked`], #2859), or in another window.
    Resumed { id: String, at: String },
    /// In a window that is there and has fewer panes now. A restore changes no such window, so it is not made (#3337).
    Gone,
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

/// The panes of `win`, a window that is there at `index`, each compared with a live pane of its own: one
/// whose Claude Code a live pane runs by its argv alone, or a pane of another window runs, is
/// [`PaneFate::Resumed`] ([`super::conversation`], #2859), and one whose Claude Code no live pane runs is
/// `missing`. A saved pane that is left when each live pane has one is [`PaneFate::Gone`] (#3337).
fn there_fates(win: &mut WindowPlan, index: u32, live: &[LayoutPane]) {
    let here = |p: &&LayoutPane| p.session == win.session && p.window == index;
    let mut free: Vec<&LayoutPane> = live.iter().filter(here).collect();
    let mut left: Vec<&mut PanePlan> = Vec::new();
    for p in &mut win.panes {
        let Run::Claude { id: Some(id), .. } = &p.run else {
            left.push(p);
            continue;
        };
        // the session its claude runs (`LayoutPane::claude_session`, #2048)
        let runs = |l: &&LayoutPane| l.claude_session.as_ref() == Some(id);
        if let Some(at) = free.iter().position(runs) {
            free.remove(at);
        // a pane of this window that is not free has its saved pane: a second one saved with that session is missing
        } else if let Some(l) = (free.iter().copied())
            .chain(live.iter().filter(|l| !here(l)))
            .find(|l| super::conversation(l) == Some(id))
        {
            free.retain(|f| f.id != l.id);
            p.fate = PaneFate::Resumed {
                id: short(id).to_string(),
                at: l.id.clone(),
            };
        } else {
            p.fate = PaneFate::There {
                missing: Some(short(id).to_string()),
            };
            left.push(p);
        }
    }
    // nothing marks a shell as the saved one, so the most alike go first: the folder and what it runs, the folder,
    // then any, as a pane that changed its folder is still there
    let alike = |p: &PanePlan, l: &LayoutPane| {
        let kind = matches!(
            (&p.run, &l.runs),
            (Run::Shell, Runs::Other) | (Run::Ssh(_), Runs::Ssh(_)) | (Run::Claude { .. }, Runs::Claude(_))
        );
        if p.cwd == l.cwd { 1 + u8::from(kind) } else { 0 }
    };
    for least in [2, 1, 0] {
        left.retain(|p| {
            let at = free.iter().position(|l| alike(p, l) >= least);
            at.map(|at| free.remove(at)).is_none()
        });
    }
    for p in left {
        p.fate = PaneFate::Gone;
    }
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
    let mut running = None;
    if let Run::Claude { id, flags, .. } = &p.run {
        let Some(id) = id.as_deref().filter(|id| crate::board::is_session_id(id)) else {
            // #2974: a save that kept no session of a claude it could not tell says why there
            return fail(flags.as_ref().err().map_or("no session id saved", |why| why).to_string());
        };
        let first = || started.iter().find(|(s, _)| s == id).map(|(_, at)| at.clone());
        running = w
            .running(id)
            .map_err(|e| format!("{target}, claude {}: whether it runs cannot be told: {e}", short(id)))?
            .or_else(first);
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
                let read = crate::resume::account(config.as_deref(), home, managed, "not resumed")
                    .map_err(String::from)
                    .and_then(|cfg| {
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
            let dir = match crate::resume::account(config.as_deref(), home, managed, "not resumed") {
                Ok(dir) => dir,
                Err(no) => return fail(no.why),
            };
            if let Err(no) = resumable(&dir, id, &folder, &target) {
                return fail(no.why);
            }
            if let Err(no) = check_flags(flags, &target) {
                return fail(no.why);
            }
            started.push((id.clone(), target));
        }
        _ => {}
    }
    Ok(match running {
        Some(at) => PaneFate::Running { at, folder },
        None => {
            // #3110: a name is one pane's in its project, that of the folder the pane starts in
            let project = |dir: &str| crate::data::fleet::project_at(dir);
            let role_held_by = live
                .iter()
                .filter(|l| !l.role.is_empty() && crate::name::same(&l.role) == crate::name::same(&p.role))
                .find(|l| crate::name::one_project(l.cwd.as_deref().and_then(project).as_deref(), project(&folder).as_deref()))
                .map(|l| place(&l.session, l.window, l.pane));
            PaneFate::Restore { role_held_by, folder }
        }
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
pub(crate) fn check_flags(flags: &Result<Vec<String>, String>, pane: &str) -> Result<(), Refused> {
    let no = |why: String| super::flags_refused(why, pane);
    let args = flags.as_ref().map_err(|why| no(why.clone()))?;
    let pass = super::pass_again(args)
        .ok()
        .filter(|pass| pass.args == *args)
        .ok_or_else(|| no("its saved flags are not ones a save keeps".into()))?;
    for p in &pass.paths {
        let at = format!("{} {}", p.flag, p.path);
        if let Some(none) = p.missing() {
            let shown = crate::store::home_path(p.path);
            let said = if p.flag == "--add-dir" || p.flag == "--plugin-dir" {
                format!("not restarted, a folder {pane} uses is gone: {shown}. Make it again")
            } else {
                format!("not restarted, a file {pane} uses is gone: {shown}. Put it back")
            };
            return Err(Refused::new(format!("{at}: {none}"), said));
        }
        if p.flag == "--settings" {
            let read = read_settings(Path::new(p.path));
            read.and_then(|text| settings_mode(&text).and_then(|()| no_helper(&text)))
                .map_err(|why| no(format!("{at}: {why}")))?;
        }
    }
    // the reason names the flag alone, as the JSON can hold a token (#2008)
    for json in &pass.settings_json {
        settings_mode(json)
            .and_then(|()| no_helper(json))
            .map_err(|why| no(format!("--settings: {why}")))?;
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

/// The transcript `claude --resume <id>` started in `folder` under the account `cfg` finds, or why
/// it would find no session, in the words a restore and a restart refuse with
/// ([`crate::data::transcript::resume_finds`]).
pub(crate) fn resumable(cfg: &Path, id: &str, folder: &str, pane: &str) -> Result<PathBuf, Refused> {
    use crate::data::transcript::Resume;
    match crate::data::transcript::resume_finds(cfg, id, folder) {
        Resume::Found(p) => Ok(p),
        Resume::Missing => Err(Refused::new(
            format!("no transcript of {} for {folder}", short(id)),
            format!("not restarted, the saved conversation of {pane} is gone. It would start empty"),
        )),
        Resume::Several => Err(Refused::new(
            format!(
                "more than one project folder holds a transcript of {}, and cockpit cannot tell which one claude --resume takes",
                short(id)
            ),
            format!("not restarted, the conversation is saved in two places. Restart {pane} by hand"),
        )),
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
        let unnamed = name_pane(w, &win.panes[first], &new.pane);
        if new_session && new.index != at {
            if let Err(e) = write(w, &["move-window", "-s", &new.window, "-t", &target].map(String::from)) {
                win.notes.push(e.refused_as(|s| format!("left at {}: tmux: {s}", new.index)));
            }
        }
        if await_start(w, win, first, &new.pane) {
            win.notes.extend(unnamed);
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
                let unnamed = name_pane(w, &win.panes[k], &new.pane);
                if await_start(w, win, k, &new.pane) {
                    win.notes.extend(unnamed);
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
    Added::Made
}

/// Gives pane `id`, just made for `p`, its saved name and description, and says why it did not. Before
/// the wait for what runs there: a resumed claude's SessionStart takes over what an agent set (#3064).
fn name_pane(w: &dyn super::World, p: &PanePlan, id: &str) -> Vec<String> {
    let desc = p
        .desc
        .as_ref()
        .filter(|_| matches!(p.fate, PaneFate::Restore { .. }))
        .and_then(|d| {
            let e = w.describe_pane(id, d, p.numbers.as_ref()).err()?;
            Some(e.named_as(&format!("the description of {id}"), |s| {
                format!("the description of {id} not set: {s}")
            }))
        });
    role_pane(w, p, id).into_iter().chain(desc).collect()
}

/// [`name_pane`]'s name.
fn role_pane(w: &dyn super::World, p: &PanePlan, id: &str) -> Option<String> {
    if p.role.is_empty() || !matches!(p.fate, PaneFate::Restore { role_held_by: None, .. }) {
        return None;
    }
    // the late line names the role and the pane too, as the refused one does
    let role = quoted(&p.role);
    w.name_pane(id, &p.role, p.role_agent)
        .err()
        .map(|e| e.named_as(&format!("role {role} on {id}"), |s| format!("role {role} not set on {id}: {s}")))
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

/// Each pane of `session` but cockpit's own, for [`make`]: [`crate::data::pane_listing_by`]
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
        } => {
            let none = crate::data::accounts::no_profile(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
            crate::resume::resume_line(id, config, flags, folder, &w.claude(), &none)
        }
        Run::Ssh(Some(argv)) => {
            let words = argv.iter().map(|a| crate::msg::sh_quote(a)).collect::<Vec<_>>().join(" ");
            Ok(Some(crate::resume::in_folder(folder, "", &words)))
        }
        _ => Ok(None),
    }
}

/// A window layout's size: the `"w"` and `"h"` of the `"L"` in the JSON that tmux 3.8 writes, or of
/// the older `<csum>,<w>x<h>,...`.
fn layout_size(layout: &str) -> Option<(u32, u32)> {
    if layout.starts_with('{') {
        let v: Value = serde_json::from_str(layout).ok()?;
        let n = |k: &str| u32::try_from(v["L"][k].as_u64()?).ok();
        return Some((n("w")?, n("h")?));
    }
    let (x, y) = layout.split(',').nth(1)?.split_once('x')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// One line per saved pane, then a line per window added elsewhere, made with fewer panes or not made, then the
/// counts. Only the counts have a pane of a window that is there, unless the pane or its Claude Code is missing,
/// or that runs without a session id.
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
    let (mut restore, mut there, mut fail, mut gone, mut total, mut homes) = (0, 0, 0, 0, 0, 0);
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
                PaneFate::Gone => {
                    gone += 1;
                    let folder = pane.cwd.as_ref().map_or(String::new(), |d| format!(" in {}", flag_word(d)));
                    format!("missing: {}{folder}", what(&pane.run))
                }
                PaneFate::Resumed { id, at } => {
                    there += 1;
                    format!("already there, claude {} runs in {at}", flag_word(id))
                }
                PaneFate::There { missing } => {
                    there += 1;
                    let Some(id) = missing else { continue };
                    format!("already there, no claude {} in it", flag_word(id))
                }
            };
            out.push_str(&format!("{}  {line}\n", place(&w.session, w.saved_index, pane.saved_index)));
        }
        let at = format!("{}:{}", flag_word(&w.session), w.saved_index);
        if let WindowFate::There { index } = w.fate
            && w.panes.iter().any(|p| p.fate == PaneFate::Gone)
        {
            // a window can have another number than in the save, and the user splits the one it has now
            let now = if index == w.saved_index {
                String::new()
            } else {
                format!(" at {index}")
            };
            notes.push_str(&format!(
                "{at}    is open{now}, so no pane is added: split it in the folder of a missing one\n"
            ));
        }
        if let WindowFate::Add { index, held_by, .. } = &w.fate {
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
    // what went wrong comes first: tm's attach line shows this line alone, and a phone cuts its end
    let part = |n: usize, what: &str| if n == 0 { String::new() } else { format!(", {n} {what}") };
    let (bad, gone, there) = (part(fail, f), part(gone, "missing"), part(there, "already there or running"));
    // #2689: tm's attach line shows this line alone, so it names the panes in your home folder
    let homes = match homes {
        0 => String::new(),
        n => format!(", {n} in your home folder"),
    };
    format!("{out}{notes}{r} {restore} of {total} panes{bad}{gone}{there}{homes}\n")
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
/// ([`super::conversation`]) wherever it is (#2453), and with two it is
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
                    .filter(|p| super::conversation(p).is_some_and(|s| w.ids.iter().any(|i| i == s)))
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
            .any(|p| p.session == session && p.window == index && matches!(p.runs, Runs::Claude(_)))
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
        role_agent: p["role_agent"] == true,
        desc: p["desc"].as_str().and_then(|d| crate::name::described(d).ok()),
        numbers: p["numbers"].as_str().and_then(Numbers::parse),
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
