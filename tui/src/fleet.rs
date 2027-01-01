//! The fleet's two headless forms and the widths a row is drawn at. The widths
//! stay because `--rows` consumers size columns from them.
use crate::branch::{FolderFault, folder_fault};
use crate::data::{Asker, Busy, Doubt, Pane, State, Verdict, fmt_dur};
use crate::refused::Refused;
use crate::resume::{Conversation, conversation_under};
use crate::theme::Theme;
use std::path::Path;

pub mod accounts_pick;
mod accounts_rename;
pub mod accounts_token;

/// The glyph pair: status glyph + review mark, the two leading columns.
pub const MARK: u16 = 2;

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Profile {
    pub name: char,
    pub wher: u16,
    pub title: u16,
    pub doing: u16,
    pub age: u16,
    pub loc: u16,
    pub pm: u16,
}

/// R is the list's inner width. The caps come from the terminal, never a
/// constant, or a row overflows and silently drops ±.
pub fn profile(r: u16) -> Profile {
    if r >= 100 {
        Profile {
            name: 'C',
            wher: 11,
            title: 22,
            doing: 28,
            age: 5,
            loc: 20,
            pm: 10,
        }
    } else if r >= 68 {
        Profile {
            name: 'B',
            wher: 10,
            title: 20,
            doing: 24,
            age: 5,
            loc: 0,
            pm: 10,
        }
    } else {
        Profile {
            name: 'A',
            wher: 0,
            title: 20,
            doing: 20,
            age: 5,
            loc: 0,
            pm: 0,
        }
    }
}

/// Which optional columns a width drops, in drop order. The contract the
/// collapse-order test pins.
pub fn dropped(r: u16) -> Vec<&'static str> {
    let p = profile(r);
    ["loc", "pm", "where"]
        .into_iter()
        .filter(|c| match *c {
            "loc" => p.loc == 0,
            "pm" => p.pm == 0,
            _ => p.wher == 0,
        })
        .collect()
}

/// `--rows`, the headless tab-separated form the bash suite can diff.
pub fn rows_text(ps: &[Pane], th: &Theme) -> String {
    ps.iter()
        .map(|p| {
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                p.sign(th, crate::data::sessions::now()).0,
                p.id,
                p.wher,
                p.label(),
                if p.state == State::NeedsInput { p.msg.clone() } else { p.does() },
                p.since.map(fmt_dur).unwrap_or_default(),
                p.loc,
                p.pm
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn rows_json(ps: &[Pane]) -> String {
    let v: Vec<serde_json::Value> = ps
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id, "where": p.wher, "state": p.state.as_str(), "title": p.label(),
                "doing": p.does(), "said": p.said, "asked": p.asked, "msg": p.msg,
                "since": p.since, "loc": p.loc, "diff": p.pm, "review": p.review,
                "session": p.sess, "path": p.path, "dir": p.dir, "job": p.job,
            })
        })
        .collect();
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

fn usage() -> i32 {
    crate::out::err_line("cockpit-tui: workdir needs one pane id like %3, after an optional --source, or --set and a folder");
    2
}

/// `cockpit-tui workdir [--source] %N` (#500): the pane's folder by [`crate::data::pane_work`]'s
/// rule (#2467), alone on one line, for scripts, which the board's `dir` is for an agent's pane;
/// with `--source`, `dir<TAB>source` (#1343). It answers every pane, from one `display-message`
/// of the board's FIELDS ([`crate::data::workdir_read`]). Exit 4 and nothing on stdout when the
/// pane is not there, an exit no board before #2467 gives, so lib/workdir.sh's pane_workdir tells
/// a gone pane from an older board's exit 1; exit 3, one line on stderr and nothing on stdout when
/// tmux does not answer that read, gives a row short of FIELDS or does not answer the read of the
/// agent list, which pane_workdir gives as its status 2; exit 2 for a missing or malformed id.
/// `workdir --set <dir> %N` makes `<dir>` the pane's folder set by hand ([`workdir_set`], #2118).
pub fn workdir_main(args: &[String]) -> i32 {
    let (source, args) = match args {
        [flag, dir, pane] if flag == "--set" && crate::board::is_pane_id(pane) => return workdir_set(dir, pane),
        [flag, rest @ ..] if flag == "--source" => (true, rest),
        _ => (false, args),
    };
    let [pane] = args else { return usage() };
    if !crate::board::is_pane_id(pane) {
        return usage();
    }
    let w = match crate::data::workdir_read(pane) {
        Ok(w) => w,
        Err(crate::data::NoWorkdir::Gone) => return 4,
        Err(crate::data::NoWorkdir::Unread) => {
            crate::out::err_line(format_args!("cockpit-tui: workdir: tmux could not read the pane {pane}"));
            return 3;
        }
    };
    if source {
        crate::out::line(format_args!("{}\t{}", w.dir, w.source.as_str()));
    } else {
        crate::out::line(&w.dir);
    }
    0
}

/// `cockpit-tui bar-branch %N` (#2467): the status bar's branch label for the pane, in
/// `@cockpit_branch`, which the bar reads, so no redraw runs a shell. The hooks run it on each
/// focus change and prompt. The folder is [`crate::data::workdir_read`]'s, the one `workdir`
/// answers, and the label [`crate::data::fleet::bar_label`]'s. The write is compare-then-set,
/// since every set-option redraws, and a label that ends in `;` keeps it
/// ([`crate::branch::semi_esc`], #1908). No label unsets the option. A pane that is gone, or
/// whose folder is empty, gets no write. A read or a write tmux failed, and an agent list it did
/// not answer, get no write either, and are said on stderr and in the log: the hooks drop stderr.
/// A write tmux did not answer in 2 s is said under the option's name as late, as it may still
/// land (#2695). Exit 0 for all of these, and 2 with a usage line for a missing or malformed id.
pub fn bar_branch_main(args: &[String]) -> i32 {
    let [pane] = args else { return bar_usage() };
    if !crate::board::is_pane_id(pane) {
        return bar_usage();
    }
    let fault = |why: &str| {
        let line = format!("cockpit-tui bar-branch {pane}: {why}");
        crate::out::err_line(&line);
        crate::data::log(&line);
    };
    let dir = match crate::data::workdir_read(pane) {
        Ok(w) => w.dir,
        Err(crate::data::NoWorkdir::Gone) => return 0,
        Err(crate::data::NoWorkdir::Unread) => {
            fault("tmux could not read the pane, so @cockpit_branch is unchanged");
            return 0;
        }
    };
    if dir.is_empty() {
        return 0;
    }
    let Some(cur) = crate::data::tmux(&["display-message", "-p", "-t", pane, "#{@cockpit_branch}"]) else {
        fault("tmux could not read @cockpit_branch, so it is unchanged");
        return 0;
    };
    let cur = cur.strip_suffix('\n').unwrap_or(&cur);
    let label = crate::data::fleet::bar_label(&dir, std::time::Instant::now() + crate::data::gitsafe::PROBE_WAIT);
    if label.as_deref().unwrap_or("") == cur {
        return 0;
    }
    let wrote = match label {
        Some(l) => {
            let l = crate::branch::semi_esc(l);
            crate::data::tmux_write_said(&["set-option", "-p", "-t", pane, "@cockpit_branch", &l])
        }
        None => crate::data::tmux_write_said(&["set-option", "-pu", "-t", pane, "@cockpit_branch"]),
    };
    if let Err(e) = wrote {
        fault(&e.named_as("@cockpit_branch", |e| format!("@cockpit_branch was not written: {e}")));
    }
    0
}

fn bar_usage() -> i32 {
    crate::out::err_line("cockpit-tui: bar-branch needs one pane id like %3");
    2
}

/// `workdir --set <dir> %N` (#2118): `<dir>` as the pane's @cockpit_dir, with its name published
/// in the same tmux call ([`crate::data::set_workdir`]), so the tab, the border and the board name
/// it at once. Nothing on stdout. Exit 2 and one line on stderr for a `<dir>` that is not an
/// absolute path to a folder that is there, or holds a control character, by the rule the session
/// hook takes its folder by ([`crate::data::workdir::settable`]), with nothing set; exit 1 and one
/// line when the read failed or answered for another pane, or the write failed. Not a hook verb:
/// the hook ABI stays.
fn workdir_set(dir: &str, pane: &str) -> i32 {
    if !crate::data::workdir::settable(dir) {
        crate::out::err_line(format_args!(
            "cockpit-tui: workdir --set: {dir:?} is not an absolute path to a folder, or holds a control character"
        ));
        return 2;
    }
    match crate::data::set_workdir(pane, dir) {
        Ok(()) => 0,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: workdir --set: {e}"));
            1
        }
    }
}

fn pane_usage() -> i32 {
    crate::out::err_line("cockpit-tui: pane needs one name, with no newline or \\x1f in it");
    2
}

/// `cockpit-tui pane <name>` (#1408): the one pane that `<name>` or `<project>/<name>` means to the
/// pane this runs in ([`crate::name::holders`], #3110), its id alone on one line. Exit 1 and nothing on stdout when no pane holds the name or tmux gives
/// no list; exit 3 when more than one does, each named on stderr and none printed, so a
/// script never takes the first; exit 2 for no name, an empty one, two, or one holding a
/// newline or a `\x1f`, which a pane's answer cannot carry whole.
pub fn pane_main(args: &[String]) -> i32 {
    let [name] = args else { return pane_usage() };
    if name.is_empty() || name.contains(['\n', '\u{1f}']) {
        return pane_usage();
    }
    let ids: Vec<String> = match crate::data::pane_names() {
        Ok(panes) => {
            let me = std::env::var("TMUX_PANE").unwrap_or_default();
            let mine = panes.iter().find(|p| p.id == me).and_then(|p| p.project.as_deref());
            let held = crate::name::holders(&panes, mine, name);
            held.into_iter().map(|p| p.id.clone()).collect()
        }
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: {why}"));
            return 1;
        }
    };
    match ids.as_slice() {
        [id] => {
            crate::out::line(id);
            0
        }
        [] => {
            crate::out::err_line(format_args!("cockpit-tui: no pane is named {name}"));
            1
        }
        _ => {
            crate::out::err_line(format_args!("cockpit-tui: {} panes are named {name}: {}", ids.len(), ids.join(" ")));
            3
        }
    }
}

fn label_usage() -> i32 {
    crate::out::err_line("cockpit-tui: label takes [--row] and one pane id like %3");
    2
}

/// `cockpit-tui label %N` (#1407): how a message names that pane, `session:window · name`,
/// cleaned for the terminal, alone on one line, for the shell's `label_ask`
/// (`scripts/lib/label.sh`): a pane the board's agent test counts by its session name, else its
/// folder's, as the plugin's format gives it, any other pane by its window name (#2116). Always
/// `·`, as the shell's own notes spell it. Nothing on stdout but the label: exit 1 when the pane
/// is gone or tmux is not reachable, 3 when tmux does not answer the read of the agent list,
/// which the agent test needs and which says nothing about the pane ([`crate::data::NoLabel`]),
/// and 2 for a missing or malformed id, or another argument. `label --row %N` is the name an agent's row has on
/// the board ([`crate::board::row_name`]), and the label above for a pane that has no row. It exits 3 too when
/// the panes can't be listed.
pub fn label_main(args: &[String]) -> i32 {
    let (row, pane) = match args {
        [pane] => (false, pane),
        [row, pane] if row == "--row" => (true, pane),
        _ => return label_usage(),
    };
    if !crate::board::is_pane_id(pane) {
        return label_usage();
    }
    if row {
        match crate::board::row_name(pane) {
            Ok(Some(name)) => {
                crate::out::line(name);
                return 0;
            }
            Ok(None) => {}
            Err(why) => {
                crate::out::err_line(format_args!("cockpit-tui: label: {why}"));
                return 3;
            }
        }
    }
    match crate::data::label_of(pane) {
        Ok(l) => {
            crate::out::line(l.spelled("·"));
            0
        }
        Err(crate::data::NoLabel::Gone) => 1,
        Err(crate::data::NoLabel::ListUnread) => 3,
    }
}

/// `cockpit-tui accounts` (#1603): each account, its config folder (#1814), in their order, as
/// [`account_lines`] says it, then on stderr each folder it skipped and why. `accounts pick` is
/// the accounts picker ([`picker`]), and `accounts start <name> %N` opens the account's
/// window (#1724). `accounts switch %N` moves `%N`'s claude to the next open account of
/// `@cockpit_pool`, through the account mod or a restart ([`accounts_switch`], #1725), and `accounts auto %N [limit]` does it when
/// `@cockpit_switch` is `auto` and the pane's own account is closed ([`accounts_auto`], #1604).
/// `accounts auto-all <name>` does that for each pane the board names account `<name>` for
/// ([`accounts_auto_all`]).
/// `accounts add %N [<name>]` makes a new account's folder and opens a window that runs
/// `accounts login <dir> <dev>:<ino>` ([`accounts_login`], #1815, #1817). `accounts dirs` prints
/// each account's name and folder for a script ([`accounts_dirs`], #2062), and with no account it
/// prints nothing and exits 0. `accounts token <name>` keeps the setup-token pasted on its terminal
/// or piped on its stdin in account `<name>`'s token file ([`accounts_token::capture`], #1817).
/// `accounts kept <file>` prints why the account mod refuses that token file, or its sig, for
/// agent-state's token-kept ([`accounts_token::kept_main`], #2334): it reads no account and has its
/// own exits. `accounts claude` prints the claude process `CLAUDE_PID` names, for agent-state's
/// account-mod loaded ([`claude_main`], #2646): it reads no account and has its own exits too.
/// Exit 1, the reason on stderr, when there is no account for any other verb, when `HOME` cannot be
/// read, when `accounts dirs` cannot print its list or a folder holds a newline, when the claude
/// path holds `=` or starts with `-`, when the folder `accounts start` would open in is gone or
/// can't be entered (#1796), when the account's settings set an `apiKeyHelper` or cannot be read for
/// one (#2606), or when tmux refuses the window, and 2 for any other arguments.
/// `accounts switch` and `accounts token` also exit 1 for each refusal they name, a restart
/// `accounts switch` makes only with a `--yes` that covers what it asks among them (#2671, #2673), `accounts switch`
/// 4 when tmux does not answer its write or the bill it wrote cannot be read back, either of which
/// may still move the pane ([`switch_main`]), and
/// `accounts auto` only for what [`auto_logged`] says. `auto-all` has its own exits
/// ([`auto_all_main`]).
/// `accounts login` says each step it could not take and exits 1 then.
pub fn accounts_main(args: &[String]) -> i32 {
    let managed = crate::data::accounts::managed_root();
    let run = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => accounts_list(),
        ["dirs"] => accounts_dirs(),
        ["pick"] => return picker(&managed),
        ["start", name, pane] if crate::board::is_pane_id(pane) => accounts_start(name, pane, &managed),
        ["switch", pane, rest @ ..] if crate::board::is_pane_id(pane) && switch_words(rest).is_some() => {
            let (extra, yes) = switch_words(rest).unwrap_or_default();
            return switch_main(pane, &extra, yes, &managed);
        }
        ["auto", pane] if crate::board::is_pane_id(pane) => auto_logged(pane, false, &managed),
        ["auto", pane, "limit"] if crate::board::is_pane_id(pane) => auto_logged(pane, true, &managed),
        ["auto-all", name] => return auto_all_main(name, &managed),
        ["add", pane] if crate::board::is_pane_id(pane) => accounts_add(pane, None),
        ["add", pane, name] if crate::board::is_pane_id(pane) => accounts_add(pane, Some(*name)),
        ["rename", old, new] => accounts_rename::rename(old, new).map(|says| says.iter().for_each(crate::out::line)),
        ["settle"] => accounts_rename::settle().map(|said| said.iter().for_each(crate::out::line)),
        ["login", dir] => return accounts_login(dir, None, &managed),
        ["login", dir, mark] => return accounts_login(dir, Some(*mark), &managed),
        ["token", name] => accounts_token::capture(name),
        ["kept", file] => return accounts_token::kept_main(file, None),
        ["kept", file, name] => return accounts_token::kept_main(file, Some(&login_mark(name))),
        ["closed", name, word, org] => accounts_closed(name, word, org),
        ["whose", name, org] => match accounts_whose(name, org) {
            Ok(None) => return 0,
            Ok(Some(why)) => {
                crate::out::line(why);
                return WRONG_TOKEN;
            }
            Err(e) => Err(e),
        },
        ["claude"] => return claude_main(None),
        ["claude", pane] if crate::board::is_pane_id(pane) => return claude_main(Some(pane)),
        _ => {
            crate::out::err_line(
                "cockpit-tui: accounts: usage: cockpit-tui accounts [pick | start <name> %N | switch %N [--seen <account>:<claude>] [--yes[=conversation|=dropped|=text|=background]...] | auto %N [limit] | auto-all <name> | add %N [<name>] | rename <name> <new name> | settle | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file> [<name>] | closed <name> <seconds>|unknown <org>|- | whose <name> <org>|- | claude [%N]]",
            );
            return 2;
        }
    };
    match run {
        Ok(()) => 0,
        Err(e) => {
            stderr_note(&e);
            1
        }
    }
}

/// #2695: `accounts switch %N` ([`accounts_switch`]): 0 when it moved the pane, with the line that
/// says how, 4 when tmux did not answer its write or the bill it wrote could not be read back,
/// either of which may still move the pane, and 1 for the rest, each line on stderr as
/// [`accounts_main`] says its error. `extra` is what the caller saw: `--seen`'s account and
/// claude, the ones the board showed when `m` was pressed (#2695, #2986). `yes` is what `--yes` or
/// each `--yes=<word>` said yes to before a restart ([`Yes`](crate::data::Yes), #2673).
fn switch_main(pane: &str, extra: &[crate::data::Seen], yes: crate::data::Yes, managed: &Path) -> i32 {
    match accounts_switch(
        pane,
        Asker::Person { yes },
        &stderr_note,
        managed,
        &mut Logins::new(),
        extra,
        &checking_line,
    ) {
        Ok(m) => {
            stderr_note(&m.said);
            0
        }
        Err(e) => {
            let exit = e.exit();
            e.refused("account not changed").tell("accounts");
            exit
        }
    }
}

/// #2646: `cockpit-tui accounts claude`: [`claude_mark`] of `CLAUDE_PID` on stdout with exit 0,
/// or why not on stderr with exit 1, a line each. agent-state's `account-mod <pane> loaded` runs
/// it for the account mod, which hands it the `CLAUDE_PID` of the claude it runs in, so the
/// loaded mark names that claude whether or not its `SessionStart` hook has run yet. With `pane`,
/// as that verb gives it, exit 5 and why when that claude is not the one in front there
/// ([`in_front`](crate::data::in_front), #2969), as a pane holds one mark, and exit 1 when that
/// cannot be read.
fn claude_main(pane: Option<&str>) -> i32 {
    use crate::data::agents::{claude_pid, hook_mark, proc_root, sandboxed};
    let pid = claude_pid();
    let read = claude_mark(pid.as_deref(), &proc_root()).map_err(|why| (why, 1)).and_then(|mark| {
        let (Some(pane), Some(pid)) = (pane, pid.as_deref()) else {
            return Ok(mark);
        };
        let row = crate::data::tmux_said(&["display-message", "-p", "-t", pane, "#{pane_pid} #{pid}"])
            .map_err(|e| (format!("tmux did not name the pane's process: {e}"), 1))?;
        let (shell, server) = row.trim_end().split_once(' ').unwrap_or_default();
        if hook_mark(&proc_root(), pid, shell, server).is_none_or(|m| sandboxed(&m)) {
            return Err((
                "cockpit cannot tell what is in front in its pane: this /proc does not show the pane's process".into(),
                1,
            ));
        }
        if crate::data::in_front(pid) == Some(false) {
            return Err(("another program is in front in its pane".into(), 5));
        }
        Ok(mark)
    });
    match read {
        Ok(mark) => {
            crate::out::line(mark);
            0
        }
        Err((why, code)) => {
            crate::out::err_line(why);
            code
        }
    }
}

/// #2646: the claude process `pid` names, under the proc root `root`, as `<pid>:<start>`
/// ([`proc_mark`](crate::data::agents::proc_mark)), the shape of `@cockpit_claude_pid`. Err says
/// why not: no `pid`, or an empty one, or one that names no process whose start can be read.
fn claude_mark(pid: Option<&str>, root: &std::path::Path) -> Result<String, String> {
    let pid = pid
        .filter(|p| !p.is_empty())
        .ok_or("CLAUDE_PID is not set, or names no claude that /proc shows above this process")?;
    crate::data::agents::proc_mark(root, pid).ok_or_else(|| format!("CLAUDE_PID {pid:?} names no process whose start time can be read"))
}

/// #1814: [`listed_lines`] on stdout, then a line on stderr for each `.claude` or `.claude-…`
/// entry that is no account, with why, so one that looks like an account says why it is not. A
/// script that reads the list gets the accounts alone. With no account, the skipped come before
/// the reason.
fn accounts_list() -> Result<(), String> {
    let found = crate::data::accounts::read()?;
    let lines = listed_lines(found.accounts);
    if let Ok(lines) = &lines {
        lines.iter().for_each(crate::out::line);
    }
    for (p, why) in &found.skipped {
        crate::out::err_line(format_args!("cockpit-tui: accounts: skipped {}: {why}", crate::store::shown(p)));
    }
    lines.map(drop)
}

/// #2062: each account as `<name>\t<dir>`, a line each, in [`accounts_list`]'s order, the dir
/// resolved and printed as its bytes, for a script that reads each account's folder. A name never
/// holds a tab, so the dir is all that follows the first one. No account prints nothing. A dir
/// that holds a newline, which a line cannot carry, is Err with nothing printed, not the accounts
/// before it either, as a list cut short would leave a folder out without a word. A stdout that
/// takes no write is Err, `cannot print`, so a script never takes a cut list for a whole one. The
/// skipped are `accounts`' to name. It reads no `@cockpit_pool`, as install.sh --check may run
/// with no tmux, so a never-used folder only the pool names is none here (#2714).
fn accounts_dirs() -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    let found = crate::data::accounts::read_with(&crate::data::accounts::no_pool)?;
    let mut out = vec![];
    for (name, dir) in &found.accounts {
        let d = dir.as_os_str().as_bytes();
        if d.contains(&b'\n') {
            return Err(format!(
                "{} holds a newline, which a line of accounts dirs cannot carry",
                crate::store::shown(dir)
            ));
        }
        out.extend_from_slice(format!("{name}\t").as_bytes());
        out.extend_from_slice(d);
        out.push(b'\n');
    }
    let mut so = std::io::stdout().lock();
    so.write_all(&out)
        .and_then(|()| so.flush())
        .map_err(|e| format!("cannot print: {e}"))
}

/// [`account_lines`] for `listed`, the accounts, or why there are none ([`kept_root`]).
fn listed_lines(listed: Vec<(String, std::path::PathBuf)>) -> Result<Vec<String>, String> {
    let root = kept_root(&listed)?;
    let shown: Vec<(&str, String)> = listed.iter().map(|(n, d)| (n.as_str(), crate::store::shown(d))).collect();
    let now = crate::data::sessions::now();
    let said = |n: &str| account_said(&root, &listed, n, now);
    Ok(account_lines(
        &shown.iter().map(|(n, d)| (*n, d.as_str())).collect::<Vec<_>>(),
        said,
    ))
}

/// Account `name` at `now`: its kept reading, and the plan limit the account mod saw (#3089). The
/// one read of an account for the switch's pick, auto mode and `cockpit-tui accounts`. `listed` gives
/// its folder, for the login the limit was met on.
fn account_said(root: &Path, listed: &[(String, std::path::PathBuf)], name: &str, now: u64) -> crate::data::accounts::Said {
    use crate::data::accounts::{limit, login_at, reading, said};
    let login = || listed.iter().find(|(n, _)| n == name).map_or(Ok(None), |(n, d)| login_at(n, d));
    said(
        reading(root, name),
        limit::left(root, name, now, login),
        now,
        crate::data::Lines::NONE,
    )
}

/// `accounts closed <name> <word> <org>` (#3089): the account mod, through agent-state's
/// `account-mod`, saw a plan limit answered on `name`'s token, which belongs to organization `org`,
/// `-` for an answer that named none. It closes the account for `word`'s time
/// ([`span`](crate::data::accounts::limit::span)) and the login it has now.
fn accounts_closed(name: &str, word: &str, org: &str) -> Result<(), String> {
    use crate::data::accounts::{limit, login_at, read};
    let found = read()?;
    let (dir, _) = account_run(&found, name)?;
    let root = kept_root(&found.accounts)?;
    let org = (org != "-").then_some(org);
    limit::write(
        &root,
        name,
        crate::data::sessions::now(),
        limit::span(word),
        login_at(name, dir)?,
        org,
    )
}

/// `accounts whose`'s exit for a token of another organization than its account's login.
const WRONG_TOKEN: i32 = 6;

/// `accounts whose <name> <org>` (#3088): the account mod, through agent-state's `account-mod`, got
/// an answer on `name`'s token that named organization `org`, or `-` for none. `Some` is why the
/// token is another account's ([`whose`](crate::data::accounts::whose)), naming the accounts whose
/// logins are in that organization, if cockpit knows any. Each ask leaves one line in the log with
/// the answer, and no id in it: `not comparable` there means that the check can catch nothing.
fn accounts_whose(name: &str, org: &str) -> Result<Option<String>, String> {
    use crate::data::accounts::{Whose, login_at, read, whose};
    let found = read()?;
    let (dir, _) = account_run(&found, name)?;
    let named = (org != "-").then_some(org);
    let is = |n: &str, d: &Path| login_at(n, d).map(|l| whose(l.and_then(|l| l.org).as_deref(), named));
    let mine = is(name, dir)?;
    let said = match mine {
        Whose::Same => "the same",
        Whose::Other => "different",
        Whose::Unknown => "not comparable",
    };
    crate::data::log(&format!("accounts: {name}'s token and its login's organization: {said}"));
    if mine != Whose::Other {
        return Ok(None);
    }
    let of: Vec<&str> = found
        .accounts
        .iter()
        .filter(|(n, d)| matches!(is(n, d), Ok(Whose::Same)))
        .map(|(n, _)| n.as_str())
        .collect();
    Ok(Some(match of.is_empty() {
        true => format!("it belongs to another organization than {name}'s login"),
        false => format!("it belongs to the organization of {}, not to {name}'s", of.join(" and ")),
    }))
}

/// The word for the login in account `name`'s folder ([`Login::mark`](crate::data::accounts::Login::mark)),
/// or `-` when it holds none or cannot be read, which [`accounts_whose`] says when it is asked.
fn login_mark(name: &str) -> String {
    let login = crate::data::accounts::read().and_then(|found| {
        let (dir, _) = account_run(&found, name)?;
        crate::data::accounts::login_at(name, dir)
    });
    login.ok().flatten().map_or_else(|| "-".into(), |l| l.mark())
}

/// Where `listed`'s readings are kept, the state folder's `tmux-cockpit/`, or why there is none:
/// no account, or no state folder.
fn kept_root(listed: &[(String, std::path::PathBuf)]) -> Result<std::path::PathBuf, String> {
    if listed.is_empty() {
        return Err("no account: no ~/.claude folder, and no ~/.claude-<name> folder".into());
    }
    let var = |k: &str| std::env::var(k).ok();
    crate::msg::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())
}

/// The accounts picker ([`accounts_pick`](mod@accounts_pick)) on the accounts and their kept
/// readings and each login's email ([`account_config`](crate::data::accounts::account_config)), as
/// the popup scripts/tm opens on prefix q runs it. Its exit and its action line are
/// the picker's. Exit 2, the reason on stderr, when there is no account, no state folder, or an
/// `accounts/` folder the store refuses (#1941). That refusal would refuse each row's reading, and
/// a row has no room for it: it is said once and whole, as the board's footer says it. #1846: as
/// it opens, each folder's claude is asked whether it is logged in, all at once, each under the
/// dir its claude runs under ([`account_run`]) and for up to
/// [`PICK_WAIT`](crate::data::accounts::PICK_WAIT), and the picker fills each row in as its
/// answer comes. #2606: a folder whose settings, or the managed ones under `managed`, set an
/// `apiKeyHelper` ([`api_key_helper`](crate::data::accounts::api_key_helper)) is not asked, as
/// claude would answer for the helper's key: that refusal is the row's no answer. A check still
/// running when the picker exits dies with it ([`bounded`](crate::panel::capture::bounded)'s
/// parent-death signal).
fn picker(managed: &Path) -> i32 {
    let mut told = accounts_rename::settle()
        .unwrap_or_else(Some)
        .map(|s| accounts_rename::sentences(&s));
    let mut told = told.take().map(|says| (String::new(), says));
    loop {
        match picked(managed, told.take()) {
            accounts_pick::Ended::Exit(rc) => return rc,
            accounts_pick::Ended::Renamed(name, says) => told = Some((name, says)),
        }
    }
}

/// One screen of the [`picker`], with what it has to tell.
fn picked(managed: &Path, told: Option<(String, Vec<String>)>) -> accounts_pick::Ended {
    use crate::data::accounts;
    let found = accounts::read().and_then(|f| kept_root(&f.accounts).map(|root| (root, f)));
    let (root, found) = match found {
        Ok(f) => f,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: accounts: {e}"));
            return accounts_pick::Ended::Exit(2);
        }
    };
    if let Err(why) = crate::store::present_dir(&root.join(crate::data::accounts::DIR), crate::store::euid()) {
        crate::out::err_line(format_args!("cockpit-tui: accounts: {why}"));
        return accounts_pick::Ended::Exit(2);
    }
    accounts::log_pool_unread(&found);
    let claude = crate::panel::request::claude_path();
    // #2541: one folder for every check; a refusal is each row's no answer
    let none = accounts::no_profile_dir(&root);
    let dirs: Vec<Result<Option<std::path::PathBuf>, String>> = found
        .accounts
        .iter()
        .map(|(name, _)| {
            let (dir, set) = account_run(&found, name)?;
            accounts::api_key_helper(managed, dir)?;
            Ok(set.map(std::path::PathBuf::from))
        })
        .collect();
    let names: Vec<String> = found.accounts.iter().map(|(name, _)| name.clone()).collect();
    let limits_of = |a: &mut accounts_pick::Account| {
        a.reading = accounts::reading(&root, &a.name);
        a.model = accounts::usage::model(&root, &a.name, crate::data::sessions::now());
    };
    let ask = |due: Vec<bool>, ended: std::sync::Arc<std::sync::atomic::AtomicBool>| {
        use accounts_pick::Answer;
        let (tx, answers) = std::sync::mpsc::channel();
        let account = |(i, (set, name)): (usize, (&Result<Option<std::path::PathBuf>, String>, &String))| {
            let (tx, claude, none, root) = (tx.clone(), claude.clone(), none.clone(), root.clone());
            let (set, name, due, ended) = (set.clone(), name.clone(), due[i], ended.clone());
            std::thread::spawn(move || {
                let go = || !ended.load(std::sync::atomic::Ordering::SeqCst);
                let said = set.clone().and_then(|set| {
                    // another window renamed the account since: a claude would make the old folder again
                    if set.as_ref().is_some_and(|d| !d.is_dir()) {
                        return Err("its folder is gone".into());
                    }
                    let status = accounts::auth_status(set.as_deref(), &claude, &none?);
                    accounts::auth_said(status, accounts::PICK_WAIT, go)
                });
                let asks = due && said == Ok(true);
                let _ = tx.send(Answer::Login(i, said));
                if let Ok(dir) = set.as_ref().map(Option::as_deref).map_err(drop)
                    && asks
                {
                    let said = accounts::usage::ask(&root, &name, dir, &claude, go);
                    let _ = tx.send(Answer::Limits(i, said));
                }
            })
        };
        let threads = dirs.iter().zip(&names).enumerate().map(account).collect();
        accounts_pick::Round { answers, threads }
    };
    let rows = found
        .accounts
        .iter()
        .map(|(name, dir)| {
            let limit = accounts::limit::left(&root, name, crate::data::sessions::now(), || accounts::login_at(name, dir));
            let email = accounts::login_at(name, dir).map(|l| l.map(|l| l.email));
            // #1817: a row has no room for why its config cannot be read, so the log has it
            if let Err(why) = &email {
                crate::data::log(&format!("accounts pick: {name}: email unknown: {why}"));
            }
            let mut a = accounts_pick::Account {
                name: name.clone(),
                email,
                reading: Ok(None),
                limit,
                login: None,
                model: None,
                asking: false,
                why: None,
            };
            limits_of(&mut a);
            a.asking = accounts::usage::stale(&root, name, &a.reading, crate::data::sessions::now());
            a
        })
        .collect();
    let home = accounts::home().unwrap_or_default();
    let new = accounts_pick::New {
        next: accounts::next_number(&home),
        refused: &|name| accounts::name_refused(&home, name),
        rename: &accounts_rename::picked,
    };
    accounts_pick::run(
        rows,
        || crate::pick::open_screen("accounts"),
        ask,
        limits_of,
        || picker_agents(&found.accounts),
        &new,
        told,
    )
}

/// The Claude agents of [`agents_paid`](crate::data::agents_paid). Not read for a single one of `accounts`, which the
/// picker shows no agents for.
fn picker_agents(accounts: &[(String, std::path::PathBuf)]) -> accounts_pick::Agents {
    if accounts.len() < 2 {
        return Ok(vec![]);
    }
    let paid = |p: &crate::data::Pane| (p.called(), p.account.clone().filter(|a| a != crate::data::accounts::UNSEEN));
    Ok(crate::data::agents_paid(accounts)?.iter().filter(|p| !p.other).map(paid).collect())
}

/// The columns and rows of the accounts picker's popup on a terminal of `w` columns ([`accounts_pick::wants`]). None of it when there is no
/// account: the picker says why in any size.
pub(crate) fn picker_wants(w: u32) -> (u32, u32) {
    let found = crate::data::accounts::read().map_or(vec![], |f| f.accounts);
    let email = |(name, dir): (String, std::path::PathBuf)| {
        let login = crate::data::accounts::login_at(&name, &dir);
        (name, login.ok().flatten().map(|l| l.email))
    };
    let agents = picker_agents(&found);
    accounts_pick::wants(&found.into_iter().map(email).collect::<Vec<_>>(), &agents, w)
}

/// #1724: a window for account `name`, as [`start_args`] builds it, after `pane`'s window and in
/// the folder the pane works in ([`pane_work`](crate::data::pane_work)), which its claude enters
/// itself (#1796). [`account_run`] gives the dir it runs under, and
/// [`run_under`](crate::data::accounts::run_under) builds the command and says which claude paths
/// it refuses. An account whose settings set an `apiKeyHelper`
/// ([`api_key_helper`](crate::data::accounts::api_key_helper), #2606), a pane whose folder is not
/// known, as `pane_work` says while the agent list is unread (#2467), and a folder tmux could not
/// enter ([`folder_refused`], #1796) are refused. [`launch`] opens the window.
fn accounts_start(name: &str, pane: &str, managed: &Path) -> Result<(), String> {
    let found = crate::data::accounts::read()?;
    let (dir, set) = account_run(&found, name)?;
    crate::data::accounts::api_key_helper(managed, dir).map_err(|why| format!("no window opened for {name}: {why}"))?;
    let none = profiles_none().map_err(|why| format!("no window opened for {name}: {why}"))?;
    let (win, cwd, at) = pane_at(pane)?.ok_or_else(|| not_there(pane))?;
    let work = crate::data::pane_work(pane, &cwd, &at)
        .map_err(|why| format!("no window opened for {name}: {why}"))?
        .0;
    if let Some(why) = folder_refused(&work.dir) {
        return Err(format!("no window opened for {name}: {why}"));
    }
    let args = start_args(&win, name, &work.dir, set, &crate::panel::request::claude_path(), &none)?;
    if set.is_some() {
        trust_said(name, dir, &stderr_note);
    }
    launch(&args)
        .map(drop)
        .map_err(|e| e.refused_as(|_| format!("tmux opened no window for {name}")))
}

/// #1725: `pane`'s claude moved to the next open account of `@cockpit_pool`
/// ([`next_open`](crate::data::accounts::next_open), fill-first), through the account mod (#1817,
/// below) or restarted, which resumes its conversation when both accounts read it from one file
/// (#2902, [`conversation_under`]), else starts a new session, only for a claude with no conversation
/// yet or on a person's yes to its loss.
/// [`switch_args`] respawns the pane, so it keeps its id and runs claude directly, as an
/// `accounts start` window does: whatever ran in the pane before ends with the restart, a shell
/// included. Only a claude between turns for `by` moves ([`Pane::busy`], #2671): the hand switch
/// and the board's `m` ask as a person, auto mode as itself. A restart would lose a turn in flight
/// or end its background subagents (#1984), and through the account mod one turn's requests go out
/// on one account (#1817). Refused, with
/// why: a pane that runs no claude ([`is_claude`](crate::data::agentid::is_claude)), one that
/// [`Pane::busy`] holds, each with its reason ([`busy_line`]), a restart of one it doubts
/// ([`Verdict::Ask`]: no state from its hooks, or an error) without a person's yes to it
/// (`Asker::Person { yes }` with `yes.background`), as a background command may still run ([`yes_line`]), one whose
/// subagent files it cannot all read or whose `@cockpit_subs` is not a count (#2029)
/// ([`take_unread`](crate::data::subagents::take_unread)), one
/// the board names no account for (with the pool's note when the pool cannot be read, #2714), no
/// pool or one that leaves the pane's account out, no other
/// open account or a reading it cannot read, a restart onto an account whose settings set an
/// `apiKeyHelper` ([`api_key_helper`](crate::data::accounts::api_key_helper), #2606), and a folder
/// tmux could not enter ([`folder_refused`]). [`launch`] restarts it. For a new session the
/// same tmux call then unsets what the hooks wrote about the claude it ends
/// ([`forget_claude`](crate::data::forget_claude), #1604), so the tile shows no state and names no
/// account until the new claude's hooks run. For a resume it names the new account ([`moved_to`]).
///
/// #1817: a claude whose account mod is loaded is not restarted. [`switch_way`] decides from the
/// pane's `@cockpit_bill_mod` and `@cockpit_bill_said`, which the mod writes through agent-state's
/// `account-mod`, and [`token_kept`] restarts a pick whose token file the mod would refuse. The
/// switch writes the next account and its token file ([`path_for`](accounts_token::path_for))
/// into `@cockpit_bill` and `@cockpit_bill_file`, and the mod sends the pane's model requests on
/// that token. A pick that is the pane's own login account unsets them. Otherwise it restarts as
/// above, the one fallback the owner allowed: "The restart switch stays as the fallback when the
/// mod is off or a token is dead"
/// (<https://github.com/TzachiSh/tmux-cockpit/issues/1599#issuecomment-7511011223>, answer 3).
/// Each way returns one line in `said` that says what it did, and the restart's line says why. The
/// switch by hand says it on stderr. Auto mode does not log it, as its own line names the move and
/// the restart's why ([`auto_pane`]). `note` carries only why the restart copied no trust. What it
/// did, with the account it moved to and the pane's label.
///
/// #2696: a pick that takes the restart is asked whether its folder is logged in ([`logged_in`]),
/// after the restart's other refusals and before any write, so the match that writes comes last.
/// The way through the account mod is not asked: the mod sends the account's setup-token, not the
/// folder's login. One claude says is not logged in is passed over, and the next open account is
/// picked, its way decided again; the line that says what it did names each one passed over and how
/// to log in to it ([`passed_words`]). With none left the switch moves nothing and says so. A
/// check that gives no answer refuses the switch with why, and no other account is tried. `asked`
/// holds the answers of this run, and `checking` is told each account before it is asked. Right
/// before the write the pane is read once more ([`unchanged`](crate::data::unchanged)): its claude
/// is the one this read saw, its turn is still over and its account the same, in that order, and
/// so is each of `extra`, what the caller saw. Else nothing is written, and the error says the
/// first that changed. #2671: `by` asks [`Pane::busy`] at both reads, the hand switch as a
/// person and auto mode as auto, and a claude this read found free may not turn doubted by the
/// second. A way through the account mod restarts nothing and asks no yes.
///
/// #2673: the restart runs only while the pane's draft mark reads `0` for its claude
/// ([`when_no_draft`](crate::data::when_no_draft)), read in the restart's own tmux call, unless a
/// person said yes to unsent or queued text (`yes.text`): the owner's rule that auto mode never
/// restarts a pane that may hold it, and that `m` asks when such text may be lost (2026-12-24). A
/// mark that reads `1`, none, or another value leaves the pane, and the error says which: for auto
/// mode [`draft_left`], by hand [`hand_left`]. The switch by hand reads the mark once before that too
/// ([`restart_asks`]), with the doubt above, so it says why before it asks claude for a login,
/// and refuses with [`yes_line`], which names each the yes does not cover. A claude without the
/// account mod writes no mark, so its hand restart needs a yes to text every time. A yes to text
/// restarts whatever the mark reads. The ways through the account mod restart nothing and read no
/// mark.
///
/// #2838: after a turn that ended in an error auto mode restarts no claude, as [`Pane::busy`] doubts
/// it: no `Stop` listed its background work, as one does after a turn that ended well.
fn accounts_switch(
    pane: &str,
    by: Asker,
    note: &dyn Fn(&str),
    managed: &Path,
    asked: &mut Logins,
    extra: &[crate::data::Seen],
    checking: &dyn Fn(&str),
) -> Result<Moved, Unswitched> {
    use crate::data::accounts;
    let act = crate::data::Act::Switch;
    let not = act.not();
    let unread = |why: String| Refused::accounts_unread(act, why);
    let (_, cwd, at) = pane_at(pane)
        .map_err(|why| Refused::no_answer(act, why))?
        .ok_or_else(|| Refused::gone(pane, not_there(pane)))?;
    let found = accounts::read().map_err(unread)?;
    let listed = &found.accounts;
    let root = kept_root(listed).map_err(unread)?;
    let restarting = crate::data::claude_of_read(pane, act, crate::data::restart_read(pane, listed), |r| &r.pane)?;
    let (p, on, login) = (&restarting.pane, restarting.on.clone(), restarting.login.clone());
    // #1984: a subagent file the read could not read leaves whether one runs unknown, and so does
    // a `@cockpit_subs` that is not a count (#2029). Nothing in this process reads subagents
    // before `agent_at`, so the reason is that read's first.
    if let Some(why) = crate::data::subagents::take_unread() {
        let why = format!("{pane} was not restarted, as the switch cannot tell whether its background subagents still run: {why}");
        return Err(Refused::maybe_busy(pane, why).into());
    }
    // Only between turns: a restart would lose the turn and end the subagents, and through the
    // account mod one turn's requests go out on one account.
    let doubt = match p.busy(by) {
        Verdict::Busy(busy) => return Err(busy_line(pane, busy, "switch").into()),
        Verdict::Ask(doubt) => Some(doubt),
        Verdict::Free => None,
    };
    // #2696: what this read saw, for the look again right before the write, and what the caller saw.
    // Its claude first: a restart unsets the pane's hook state, so a pane another run restarted
    // would read as one that started working (#2695)
    let label = p.full_label().spelled("·");
    let claude = crate::data::claude_id(p);
    let read = Read::new(p, found, root, on, login)?;
    let on = read.on.clone();
    let mut seen = vec![
        crate::data::Seen::Idle { by, free: doubt.is_none() },
        crate::data::Seen::Account(Some(on.clone())),
    ];
    seen.extend_from_slice(extra);
    let found = &read.found;
    // #2696: the pick, and for a restart each refusal and the login check, all before any write,
    // so the match below only writes. An account claude says is not logged in is passed over and
    // the next open one picked.
    let mut passed = Vec::new();
    // #2673: the claude for the spent mark of a pane that auto mode leaves, as the board shows the
    // mark for that claude alone
    let named = || Some(read.named.clone()).filter(|c| crate::data::agents::names_claude(c));
    // #2902: how a restart starts the claude, and a new session's folder refused
    let start_of = |talk| match talk {
        Conversation::Resumes(r) => Ok(Start::Resume(r)),
        Conversation::None | Conversation::Lost(_) => {
            let path = crate::data::pane_work(pane, &cwd, &at)
                .map_err(|why| Refused::new(why, format!("{not}, tmux didn't answer. Try again")))?
                .0
                .dir;
            match folder_refused(&path) {
                Some(why) => Err(crate::resume::no_start(why, &path, not, "try again")),
                None => Ok(Start::New(path)),
            }
        }
    };
    // #2673: the @panestate a hand restart's draft gate holds it to, as the look below read it
    let mut state_seen = None;
    let (next, mut go) = loop {
        let (next, way) = read.pick(pane, &passed)?;
        let (why, marked) = match way {
            Way::Mod => break (next, Go::Mod),
            Way::Clear => break (next, Go::Clear),
            Way::Unmarked(why) => (why.to_string(), false),
            Way::Restart(why) => (why, true),
        };
        // auto mode's refusal leaves the pane on its closed account, as for the draft gate, with the
        // spent mark
        let refused = |no: Refused| no.because(|why| format!("{pane} was not restarted under {next}: {why}"));
        read.free(pane, by).map_err(|no| {
            let no = refused(no);
            match by {
                Asker::Auto => Unswitched::Left(no.why, named()),
                Asker::Person { .. } => Unswitched::Not(no),
            }
        })?;
        if by == Asker::Auto && doubt.is_some() {
            return Err(Unswitched::Left(
                format!("{pane} was not restarted under {next}: {ERROR_LEFT}"),
                named(),
            ));
        }
        if !marked && by == Asker::Auto {
            let (why, claude) = unmarked_left(draft_read(pane).as_deref());
            return Err(Unswitched::Left(format!("{pane} was not restarted under {next}: {why}"), claude));
        }
        let (dir, set) = account_run(found, &next).map_err(unread)?;
        accounts::api_key_helper(managed, dir).map_err(refused)?;
        // #2902: the conversation goes on, or a person says yes to its loss, and auto mode leaves
        // the pane
        let talk = conversation_under(pane, &restarting, &next, set.unwrap_or_default());
        let loses = Loses::of(&talk);
        if by == Asker::Auto
            && let Some(why) = loses.words()
        {
            return Err(Unswitched::Left(format!("{pane} was not restarted under {next}: {why}"), named()));
        }
        state_seen = hand_yes(pane, by, doubt, loses.conversation.as_deref(), &loses.dropped)?;
        let none = profiles_none().map_err(|why| refused(crate::resume::no_folder(why)))?;
        let start = start_of(talk).map_err(refused)?;
        match logged_in(asked, &next, set, &none, checking) {
            Ok(true) => {
                break (
                    next,
                    Go::Restart {
                        why,
                        dir,
                        set,
                        none,
                        start,
                        loses,
                    },
                );
            }
            Ok(false) => passed.push(next),
            Err(e) => {
                return Err(refused(Refused::new(
                    format!("no word on whether {next} is logged in, as {e}"),
                    format!("{not}, is {next} logged in? See the accounts with prefix q"),
                ))
                .into());
            }
        }
    };
    let also = passed_words(&passed);
    seen.insert(0, crate::data::Seen::Claude(claude));
    // #2696: the login check above can wait on claude, so the pane is read once more right before
    // the write, and a pane that started a turn, was restarted by another run or moved to another
    // account in the meantime is left as it is
    // #2695: the trust copy, for a restart onto an account other than main, comes before that
    // look, so nothing but the look stands between it and the write
    if let Go::Restart { dir, set: Some(_), .. } = &go {
        trust_said(&next, dir, note);
    }
    if let Go::Restart { set, start, loses, .. } = &mut go {
        seen.push(crate::data::Seen::Alone);
        // #2902: a restart that loses no conversation is asked again of the pane as it is now, since a
        // claude with none may have got one during the login check, or the file may be another. A pane
        // that changed says that instead
        if loses.conversation.is_none() {
            let changed = |why: String| {
                Unswitched::Changed(match crate::data::unchanged(pane, act, &seen) {
                    Ok(()) => Refused::changed(pane, format!("{pane} was not restarted under {next}: {why}")),
                    Err(no) => no,
                })
            };
            let now = crate::data::claude_of_read(pane, act, crate::data::restart_read(pane, &found.accounts), |r| &r.pane)
                .map_err(Unswitched::Changed)?;
            let talk = conversation_under(pane, &now, &next, set.unwrap_or_default());
            let now = Loses::of(&talk);
            if let Some(why) = now.words().filter(|_| now != *loses) {
                return Err(changed(why));
            }
            *start = start_of(talk).map_err(|no| changed(no.why))?;
        }
    }
    crate::data::unchanged(pane, act, &seen).map_err(Unswitched::Changed)?;
    match go {
        Go::Mod => {
            let (file, _) = token_of(&next).map_err(|why| bad_token(why, &next))?;
            write_bill(pane, &next, &file, None)?;
            Ok(Moved {
                said: format!("{pane} is billed to {next} through the account mod{also}"),
                to: next,
                label,
                restart: None,
                passed,
            })
        }
        Go::Clear => {
            // #2673: and the spent mark, as the pane moves on
            let sets: Vec<_> = [crate::data::SPENT].into_iter().chain(BILLED).map(|o| (o, None)).collect();
            crate::data::tmux_write_said(&crate::data::twice_q(pane, &sets))
                .map_err(|e| Unswitched::Write(e.map_refused(|_| format!("tmux did not bill {pane} to {next}"))))?;
            bill_held(pane, "", None, &next, &format!("billed to its login account {next}"))?;
            Ok(Moved {
                said: format!("{pane} is billed to its login account {next} again{also}"),
                to: next,
                label,
                restart: None,
                passed,
            })
        }
        Go::Restart { why, set, none, start, .. } => {
            let args = match &start {
                Start::New(path) => {
                    let mut args = switch_args(pane, &next, path, set, &crate::panel::request::claude_path(), &none)
                        .map_err(|why| crate::resume::no_claude(why, not))?;
                    args.extend(crate::data::forget_claude(pane));
                    args
                }
                Start::Resume(r) => {
                    let mut args = r.args(pane);
                    args.extend(moved_to(pane, set));
                    args
                }
            };
            gated_launch(pane, by, args, state_seen.as_deref(), &format!(" under {next}"), "switch")?;
            let why = match &start {
                Start::New(_) => why,
                Start::Resume(r) => {
                    r.shown(p)
                        .map_err(|no| Unswitched::Unsure(no.because(|why| format!("restarted under {next}, but {why}"))))?;
                    format!("{why}; it {}", r.did())
                }
            };
            Ok(Moved {
                said: format!("{pane} restarts under {next}, not through the account mod: {why}{also}"),
                to: next,
                label,
                restart: Some(why),
                passed,
            })
        }
    }
}

/// #2671, #2673: a hand restart goes only on a person's yes to each thing it may lose, a background
/// command the rule doubts for `doubt`, unsent or queued text, the pane's conversation for the reason
/// `conversation` gives (#2902), and what a resume starts the claude without that changes its
/// session, `dropped`, and one refusal names each the yes does not cover ([`yes_line`]). `Ok` with the @panestate
/// read beside the draft mark: when the person said yes to the background, [`gated_launch`]
/// restarts the pane only while it still reads that. `Ok(None)` when there was no read: auto mode
/// ([`Asker::Auto`]) asks no yes, and a yes to unsent or queued text needs no look at the mark.
pub(crate) fn hand_yes(
    pane: &str,
    by: Asker,
    doubt: Option<Doubt>,
    conversation: Option<&str>,
    dropped: &[String],
) -> Result<Option<String>, Refused> {
    let Asker::Person { yes } = by else {
        return Ok(None);
    };
    let doubt = doubt.filter(|_| !yes.background);
    let conversation = conversation.filter(|_| !yes.conversation);
    let dropped: &[String] = if yes.dropped { &[] } else { dropped };
    let look = if yes.text { None } else { Some(draft_read(pane)) };
    let unsent = look.as_ref().and_then(|r| restart_asks(r.as_deref()));
    if let Some(line) = yes_line(pane, yes, doubt, unsent.as_deref(), conversation, dropped) {
        return Err(would_lose(line, pane));
    }
    Ok(look
        .flatten()
        .and_then(|r| draft_fields(Some(r.as_str())).map(|(_, _, s)| s.to_string())))
}

/// The refusal for `why` the token file of account `next` cannot be used.
fn bad_token(why: String, next: &str) -> Refused {
    Refused::see_log(why, format!("account not changed, {next} has a bad token file"))
}

/// The refusal for `why` a restart of `pane` loses what no yes covers.
fn would_lose(why: String, pane: &str) -> Refused {
    let said = format!("{pane} would lose something. Press the key again to see what, then decide");
    Refused::new(why, said)
}

/// #2673: tmux runs the restart `args` of `pane` for `by`, auto mode's restart, and a hand one with
/// no yes to unsent or queued text, behind the draft gate
/// ([`when_no_draft`](crate::data::when_no_draft)).
/// `state_seen` is [`hand_yes`]'s @panestate, and `under` follows "restarted" and
/// `restart <pane>` in each refusal: ` under <account>` for the switch. `verb` names the act in
/// what to do once a turn that started is done: `switch` or `restart` ([`hand_left`]). `Err` when
/// tmux refused or did not answer the call, and when the gate left the pane, with why
/// ([`draft_left`], [`hand_left`]), and for auto mode the claude of its spent mark
/// ([`Unswitched::Left`], [`spent_claude`]). #3064: an agent's name and description stay with the pane through the
/// restart ([`KEPT`](crate::name::KEPT)), marked ahead of the respawn, so the end of the claude before
/// does not take them off.
pub(crate) fn gated_launch(
    pane: &str,
    by: Asker,
    mut args: Vec<String>,
    state_seen: Option<&str>,
    under: &str,
    verb: &str,
) -> Result<(), Unswitched> {
    use crate::name::{KEPT, OWNED};
    let keep = OWNED.map(|(by, _)| {
        let (set, keep) = (format!("#{{{by}}}"), format!("set-option -pq -t {pane} {by} {KEPT}"));
        ["if-shell", "-F", "-t", pane, &set, &keep, ";"].map(String::from)
    });
    args.splice(0..0, keep.concat());
    let gate = !matches!(by, Asker::Person { yes } if yes.text);
    // auto mode holds the restart to a turn that ended well (#2838), and a hand restart with no yes
    // to the background to one that is over; one a person said yes to the background for, to the
    // @panestate its look read, which a claude with no state or a cut turn holds too
    let act = if verb == "switch" {
        crate::data::Act::Switch
    } else {
        crate::data::Act::Restart
    };
    let refused = |why: String| format!("{pane} was not restarted{under}: {why}");
    let unasked = || Refused::no_answer(act, refused(NO_DRAFT_WORD.to_string()));
    let want = match by {
        Asker::Auto => Some(State::Done.as_str()),
        Asker::Person { yes } if gate && yes.background => Some(state_seen.ok_or_else(unasked)?),
        _ => None,
    };
    if gate {
        // the claude in front, as the format in the gate sees no process (#2983)
        let read = draft_read(pane);
        let (_, claude, _) = draft_fields(read.as_deref()).ok_or_else(unasked)?;
        args = crate::data::when_no_draft(pane, &args, claude, want).ok_or_else(|| {
            let why = format!(
                "its @panestate reads {:?}, which the draft gate cannot test",
                want.unwrap_or_default()
            );
            Refused::changed(pane, refused(why))
        })?;
    }
    // the call opens with an if-shell, and what tmux may still make of it is the restart
    let said = launch(&args);
    let left = gate && said.as_ref().is_ok_and(|s| s.trim_end() == crate::data::LEFT);
    // the restart ended the old state, and the bar's sums follow in a call of their own. One that tmux
    // did not answer in time may still land
    if !left && !matches!(said, Err(crate::data::WriteError::Refused(_))) {
        if let Err(why) = crate::panestate::recount(pane) {
            crate::data::log(&format!("the sums after the restart of {pane}: {why}"));
        }
    }
    said.map_err(|e| {
        let e = match e {
            crate::data::WriteError::Late(_) => crate::data::WriteError::Late(format!("the restart of {pane}")),
            e => e,
        };
        Unswitched::Write(e.map_refused(|_| format!("tmux did not restart {pane}{under}")))
    })?;
    if left {
        let mark = draft_read(pane);
        return Err(match by {
            Asker::Auto => Unswitched::Left(refused(draft_left(mark.as_deref())), spent_claude(mark.as_deref())),
            Asker::Person { yes } => {
                let why = refused(hand_left(mark.as_deref(), want, yes, verb));
                if draft_why(mark.as_deref(), want) == TURN_STARTED {
                    Refused::works_again(pane, why).into()
                } else {
                    would_lose(why, pane).into()
                }
            }
        });
    }
    Ok(())
}

/// #1817: what a switch writes of a pane's bill: the account, its token file, what the mod said of
/// the one before, and since when the limits count (#3254).
const BILLED: [&str; 4] = ["@cockpit_bill", "@cockpit_bill_file", "@cockpit_bill_said", crate::data::RL_FROM];

/// #1817: bills `pane` to account `next`, whose token file is `file`, for the switch, and for R of a
/// pane billed before (#2868), which names in `again` the claude it started: tmux then tests in the
/// same call that the pane still runs that claude and has no bill, so a switch in between stands.
/// `Ok(false)` when that test did not hold, with nothing written. Read back by [`bill_held`].
pub(crate) fn write_bill(pane: &str, next: &str, file: &str, again: Option<&str>) -> Result<bool, Unswitched> {
    // #2774: the bill is unset first and set last. One stall of the server cuts one copy
    // of one set, which twice_q's other copy makes good; two stalls can cut both copies of
    // a set. When both copies of the last set are lost, the unset first leaves the pane on
    // its login account, never the old account's name with the new account's file. The
    // order does not help when both copies of the file set are lost, the new name with the
    // old file: the read back below finds that, and any other loss.
    // #2673: the spent mark goes first, as the pane moves on
    let sets = [
        (crate::data::SPENT, None),
        (BILLED[0], None),
        (BILLED[1], Some(file)),
        (BILLED[2], None),
        (BILLED[3], None),
        (BILLED[0], Some(next)),
    ];
    let mut args: Vec<String> = crate::data::twice_q(pane, &sets).into_iter().map(String::from).collect();
    if let Some(claude) = again {
        // a mark of another shape never goes into the format
        if crate::data::agents::split_key(claude).is_none() {
            return Ok(false);
        }
        // the `1` is picked after both compares, so a test tmux's format time limit cuts writes nothing
        let test = format!("#{{?#{{&&:#{{==:#{{@cockpit_claude_pid}},{claude}}},#{{==:#{{@cockpit_bill}},}}}},1,0}}");
        let left = format!("display-message -p -l {}", crate::data::LEFT);
        args = ["if-shell", "-F", "-t", pane, &test, &crate::data::branch_body(&args), &left]
            .map(String::from)
            .to_vec();
    }
    let said = crate::data::tmux_write_said(&args.iter().map(String::as_str).collect::<Vec<_>>())
        .map_err(|e| Unswitched::Write(e.map_refused(|_| format!("tmux did not bill {pane} to {next}"))))?;
    if again.is_some() && said.trim_end() == crate::data::LEFT {
        return Ok(false);
    }
    let on = format!("on {next}");
    bill_held(pane, next, Some((file, &["", on.as_str()][..])), next, &format!("billed to {next}"))?;
    Ok(true)
}

/// #2868: the token file for billing a pane to `bill` again after R restarted it, or why the account
/// mod could not bill it: `bill` is none of the accounts `listed`, or the mod would refuse its file
/// ([`token_of`]).
pub(crate) fn bill_again(bill: &str, listed: &[(String, std::path::PathBuf)]) -> Result<String, Refused> {
    let why = |why: String| format!("the account mod bills it to {bill}, and a restart could not bill it so again: {why}");
    if !listed.iter().any(|(n, _)| n == bill) {
        return Err(Refused::new(
            why(format!("{bill} is no account any more")),
            format!("not restarted, its account {bill} is gone. Restart it by hand on another"),
        ));
    }
    let bad = |said: String| Refused::see_log(why(said), format!("not restarted, {bill} has a bad token file"));
    match token_of(bill).map_err(bad)? {
        (file, None) => Ok(file),
        (_, Some(refused)) => Err(bad(refused)),
    }
}

/// #2774: pane `pane`'s bill, its file and what the mod said, read back after the switch wrote
/// them in one read labelled `bill read` ([`crate::layout::pane_read`]): `Ok` when the bill is
/// `want` and, with `rest`, its file is `rest`'s and what the mod said is one of its words, as
/// the mod may write `on <account>` between the write and the read. With no `rest`, an empty bill
/// is the login account whatever its file and said hold, as the mod bills nothing on an empty
/// bill (account.js, engine). Else why, naming what tmux holds, and when its bill already
/// names `next`, the account the switch went to, how to write it whole again, as a new switch
/// would move on from that account. A pane that is gone is an error too: the write's `-q`
/// ([`crate::data::twice_q`]) hides whether it landed. A read cut three times or failed is
/// [`Unswitched::Unsure`]: the write may have landed. `is` names what the pane should be.
fn bill_held(pane: &str, want: &str, rest: Option<(&str, &[&str])>, next: &str, is: &str) -> Result<(), Unswitched> {
    let fields = [
        crate::data::clean_option!("@cockpit_bill"),
        crate::data::clean_option!("@cockpit_bill_file"),
        crate::data::clean_option!("@cockpit_bill_said"),
    ]
    .join("\u{1f}");
    match crate::layout::pane_read("bill read", pane, &fields) {
        Ok(Some(held)) => {
            let mut fields = held.split('\u{1f}');
            let mut field = || fields.next().unwrap_or("");
            let (bill, file, was) = (field(), field(), field());
            if bill == want && rest.is_none_or(|(f, said)| file == f && said.contains(&was)) {
                return Ok(());
            }
            let help = if bill == want {
                format!(
                    "its bill already names {next}, so a switch now would move on from it: switch on to another account and back to {next}, which writes the whole bill again"
                )
            } else {
                "switch again".to_string()
            };
            Err(Refused::new(
                format!("{pane} is not {is}: tmux holds bill {bill:?}, file {file:?}, said {was:?}; {help}"),
                "the account may not have changed. See its account on the board, then try again",
            )
            .into())
        }
        Ok(None) => Err(Refused::new(
            format!("{pane} is gone, so whether it is {is} could not be read"),
            format!("nothing done, {pane} is closed already"),
        )
        .into()),
        Err(why) => Err(Unswitched::Unsure(Refused::new(
            format!("{pane} may be {is} or not: its bill could not be read back: {why}"),
            MAYBE,
        ))),
    }
}

/// #2696: how [`accounts_switch`] moves a pane to the account it picked, each refusal made: [`Way`]
/// with what a restart runs under, the account's `dir`, the dir its claude runs under, `set`
/// ([`account_run`]), the empty folder `none` ([`profiles_none`]), how its claude starts, and what that loses.
enum Go<'a> {
    Mod,
    Clear,
    Restart {
        why: String,
        dir: &'a Path,
        set: Option<&'a str>,
        none: std::path::PathBuf,
        start: Start,
        loses: Loses,
    },
}

/// #2902: how a restart starts the pane's claude: a new session in the pane's folder, or its
/// conversation resumed.
enum Start {
    New(String),
    Resume(Box<crate::resume::Resuming>),
}

/// #2902: tmux's arguments that name on `pane` the account a resume moved it to, `set` the dir its
/// claude runs under ([`account_run`]), as the hooks record it, for `accounts switch` to put after its
/// `respawn-pane` in the same call: a respawn tmux refuses ends the list, and the pane keeps its
/// account. A claude with no cockpit hooks never records it itself. The allowance and the spent mark
/// were the old account's. Twice, as [`twice_q`](crate::data::twice_q) says.
fn moved_to(pane: &str, set: Option<&str>) -> Vec<String> {
    let sets = [
        ("@cockpit_cfg", set),
        ("@cockpit_cfg_unseen", None),
        ("@panestate_rl", None),
        (crate::data::SPENT, None),
    ];
    let mut args = vec![";".to_string()];
    args.extend(crate::data::twice_q(pane, &sets).into_iter().map(String::from));
    if set.is_some() {
        args.extend([";", "set-option", "-gq", "@cockpit_cfg_any", "1"].map(String::from));
    }
    args
}

/// #2902: what a restart under another account loses of the pane's session, which a person says yes
/// to and auto mode never does: the conversation, with why, or what its resume starts it without.
#[derive(Default, PartialEq)]
pub(crate) struct Loses {
    pub(crate) conversation: Option<String>,
    pub(crate) dropped: Vec<String>,
}

impl Loses {
    fn of(talk: &Conversation) -> Loses {
        let (conversation, dropped) = match talk {
            Conversation::None => (None, Vec::new()),
            Conversation::Resumes(r) => (None, r.changes.clone()),
            Conversation::Lost(why) => (Some(why.clone()), Vec::new()),
        };
        Loses { conversation, dropped }
    }

    /// Why auto mode leaves the pane, or `None` when nothing is lost.
    fn words(&self) -> Option<String> {
        let gone = self.conversation.as_deref().map(conversation_why);
        gone.or_else(|| (!self.dropped.is_empty()).then(|| dropped_why(&self.dropped)))
    }
}

/// #2902: a restart that loses the conversation, as each refusal says it, `why` as
/// [`Conversation::Lost`] holds it.
fn conversation_why(why: &str) -> String {
    format!("a restart would lose its conversation, as {why}")
}

fn dropped_why(dropped: &[String]) -> String {
    format!("a resume starts it without {}", dropped.join(", "))
}

/// #2696: each account's login as `claude auth status` answered it in one run of the switch, by
/// name, a no answer too: auto mode's run for a closing account ([`accounts_auto_all`]) asks
/// once for an account however many of its panes pick it. Nothing keeps it after the run.
type Logins = std::collections::HashMap<String, Result<bool, String>>;

/// #2696: whether account `name`, about to take a restart, is logged in: `claude auth status`
/// under `set`, the dir its claude runs under, with Anthropic profiles read from `none`
/// ([`auth_status`](crate::data::accounts::auth_status)), for up to
/// [`PICK_WAIT`](crate::data::accounts::PICK_WAIT), as the accounts picker asks it
/// ([`auth_said`](crate::data::accounts::auth_said)). An answer in `asked` is taken from there,
/// and a new one kept in it. `checking` is told the account before claude is asked.
fn logged_in(asked: &mut Logins, name: &str, set: Option<&str>, none: &Path, checking: &dyn Fn(&str)) -> Result<bool, String> {
    use crate::data::accounts;
    if let Some(said) = asked.get(name) {
        return said.clone();
    }
    checking(name);
    let status = accounts::auth_status(set.map(Path::new), &crate::panel::request::claude_path(), none);
    let said = accounts::auth_said(status, accounts::PICK_WAIT, || true);
    asked.insert(name.to_string(), said.clone());
    said
}

/// #2696: what the switch by hand prints on stdout before it asks claude whether account `name` is
/// logged in, as that can take up to [`PICK_WAIT`](crate::data::accounts::PICK_WAIT): the board's
/// `m` shows it while it waits (scripts/cockpit-board).
fn checking_line(name: &str) {
    crate::out::line(format_args!(
        "cockpit: checking the login of {name} (up to {} s)",
        crate::data::accounts::PICK_WAIT.as_secs()
    ));
}

/// #2696: how to log in to the accounts `passed`, which claude says are not logged in: a claude
/// started under one from the accounts picker, and Claude Code's `/login` in it.
fn log_in(passed: &[String]) -> String {
    let which = if passed.len() == 1 { "it" } else { "each" };
    format!("start a claude under {which} from the accounts picker and run /login")
}

/// #2696: what a switch that moved a pane says of the accounts it passed over as not logged in,
/// and how to log in to them, or nothing when it passed over none.
fn passed_words(passed: &[String]) -> String {
    if passed.is_empty() {
        return String::new();
    }
    format!("; passed over {}, not logged in: {}", passed.join(", "), log_in(passed))
}

/// #2671: the refusal of `pane`, which [`Pane::busy`] holds for `busy`, with what to do next where
/// there is something to do, `verb` naming the act: `switch` for `accounts switch`, `restart`
/// for `resume restart`.
pub(crate) fn busy_line(pane: &str, busy: Busy, verb: &str) -> Refused {
    let act = if verb == "switch" { "change its account" } else { "restart it" };
    let first = if verb == "switch" { "Change its account" } else { "Restart it" };
    let said = match busy {
        Busy::Running => format!("{pane} is working. {first} when it is done"),
        Busy::Asking => format!("{pane} waits for your answer. Answer it, then {act} when it is done"),
        Busy::Subagents | Busy::Behind => format!("{pane} has work in the background. {first} when that is done"),
        Busy::NoState => format!("{pane} may have work in the background"),
        Busy::Job => format!("{pane} shows a background job, so there is nothing to restart"),
    };
    let unsure = matches!(busy, Busy::NoState);
    let why = match busy {
        Busy::Running => format!("{pane} is running a turn: {verb} it once it is done"),
        Busy::Asking => format!("{pane} waits for an answer in its turn: {verb} it once it is done"),
        Busy::Subagents => format!("{pane} has background subagents still running: {verb} it once they are done"),
        Busy::NoState => format!("{pane} has no state from its hooks yet, so a turn may be running: {verb} it once it is done"),
        Busy::Job => format!("{pane} shows a background job's session, not a claude of its own, so there is nothing to {verb}"),
        Busy::Behind => format!("{pane} ended its turn, but something it started still runs: {verb} it once that is done"),
    };
    if unsure {
        Refused::see_log(why, said)
    } else {
        Refused::new(why, said)
    }
}

/// The refusal of `pane`, whose claude may run in a sandbox that a restart would start it without.
pub(crate) fn apart(pane: &str, why: String) -> Refused {
    let said = format!("{pane} may run in a sandbox and would lose it. Close it and start it by hand");
    Refused::new(why, said)
}

/// #2671: why a restart may cut off a background command of a claude [`Pane::busy`] doubts for
/// `doubt`, as the switch's refusal says it.
fn doubt_why(doubt: Doubt) -> String {
    let why = match doubt {
        Doubt::Behind => return "something it started still runs, and claude would lose track of it".into(),
        Doubt::NoState => "has no state from its hooks, as before its first prompt or after Esc",
        Doubt::Error => "ended its turn in an error",
    };
    format!("it {why}, so a background command may still be running, and claude would lose track of it")
}

/// #2671, #2673: the refusal to restart `pane` by hand, for each thing the restart may lose that
/// the person's yes does not cover: unsent or queued text for `unsent`'s reason
/// ([`restart_asks`]), a background command [`Pane::busy`] doubts for `doubt` ([`doubt_why`]), the
/// conversation for `conversation`'s reason, and what the resume starts the claude without that
/// changes its session, `dropped`, all in one line. It says why, then the flags of what `yes`
/// covered and what it names ([`yes_flags`]): the board's question, asked again. `None` when none is there: nothing to ask.
fn yes_line(
    pane: &str,
    yes: crate::data::Yes,
    doubt: Option<Doubt>,
    unsent: Option<&str>,
    conversation: Option<&str>,
    dropped: &[String],
) -> Option<String> {
    let (mut why, mut need) = (Vec::new(), yes);
    if let Some(c) = conversation {
        why.push(conversation_why(c));
        need.conversation = true;
    }
    if let Some(u) = unsent {
        why.push(format!("{u}, and a restart loses any such text"));
        need.text = true;
    }
    if let Some(d) = doubt {
        why.push(doubt_why(d));
        need.background = true;
    }
    if !dropped.is_empty() {
        why.push(dropped_why(dropped));
        need.dropped = true;
    }
    if why.is_empty() {
        return None;
    }
    let (why, flags) = (why.join(", and "), yes_flags(need));
    Some(format!("{pane} was not restarted: {why}: pass {flags} to restart it anyway"))
}

/// #2671: `yes` as the flags that say it, for a refusal that names what to pass: each word, as a
/// plain `--yes` would also say yes to what the refusal did not name.
fn yes_flags(yes: crate::data::Yes) -> String {
    let words = yes.words().unwrap_or_default();
    words.split(' ').map(|w| format!("--yes={w}")).collect::<Vec<_>>().join(" ")
}

/// #2671: what [`accounts_switch`] reads of a pane, after its claude and its turn, for its pick:
/// the accounts, the folder readings are kept under, the pane's account and login account, the pool,
/// the clock, and the pane's process with the account mod's mark and what the mod said.
struct Read {
    found: crate::data::accounts::Found,
    root: std::path::PathBuf,
    on: String,
    login: Option<String>,
    pool: Vec<String>,
    now: u64,
    pid: String,
    /// `@cockpit_claude_pid` ([`named_now`](crate::data::agents::named_now))
    named: String,
    mark: String,
    said: String,
}

/// Why the account of the claude in `p` can't be changed, as the board names none that pays for it.
pub(crate) fn no_account(p: &crate::data::Pane) -> Refused {
    let pane = &p.id;
    let said = if p.own_key {
        format!("account not changed, {pane} pays with a key of its own, so cockpit can't move it")
    } else {
        format!("account not changed, the account of {pane} isn't known. Send it a prompt first")
    };
    Refused::new(format!("the board names no account for {pane}"), said)
}

impl Read {
    /// `p`'s read, off `found` and `root`, with `on` and `login` as [`agent_at`](crate::data::agent_at)
    /// named them. Refused, with why: no account named for the pane (with the pool's note when the
    /// pool cannot be read, #2714), no pool or one that leaves the pane's account out, and no answer
    /// from tmux on the pane's process and marks.
    fn new(
        p: &crate::data::Pane,
        found: crate::data::accounts::Found,
        root: std::path::PathBuf,
        on: Option<String>,
        login: Option<String>,
    ) -> Result<Read, Unswitched> {
        use crate::data::accounts;
        let pane = p.id.as_str();
        let on = on.filter(|n| n != accounts::UNSEEN).ok_or_else(|| {
            no_account(p).because(|why| found.with_pool_note(format!("{why}, so the switch cannot tell which one it leaves")))
        })?;
        let silent = |why: String| Refused::new(why, "account not changed, tmux didn't answer. Try again");
        let raw = crate::data::global_option("@cockpit_pool").map_err(silent)?;
        let pool = accounts::pool(&raw, &found.accounts).map_err(|no| no.because(|why| found.with_pool_note(why.to_string())))?;
        if !pool.contains(&on) {
            return Err(Refused::new(
                format!("{pane} runs on account {on}, which @cockpit_pool leaves out, so it stays there"),
                format!("account not changed, {on} isn't in @cockpit_pool. Add it there to allow it"),
            )
            .into());
        }
        let marks = crate::data::tmux(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_pid}\u{1f}#{@cockpit_claude_pid}\u{1f}#{@cockpit_agent_cmd}\u{1f}#{@cockpit_bill_mod}\u{1f}#{@cockpit_bill_said}",
        ])
        .ok_or_else(|| silent(format!("tmux did not say whether {pane}'s claude has the account mod")))?;
        let f: Vec<&str> = marks.trim_end_matches('\n').splitn(5, '\u{1f}').collect();
        let [pid, named, stored, mark, said] = f[..] else {
            return Err(silent(format!("tmux did not say whether {pane}'s claude has the account mod")).into());
        };
        let now = crate::data::sessions::now();
        Ok(Read {
            found,
            root,
            on,
            login,
            pool,
            now,
            pid: pid.to_string(),
            named: crate::data::agents::named_now(named, stored, pid).to_string(),
            mark: mark.to_string(),
            said: said.to_string(),
        })
    }

    /// #1817, #2696: the next open account of the pool after the pane's, passing over `passed`, and
    /// the way the switch goes to it: [`switch_way`] off the mod's mark, then [`token_kept`]. The
    /// one pick, for the switch's loop and the board's question ([`restarts`], #2671).
    fn pick(&self, pane: &str, passed: &[String]) -> Result<(String, Way), Unswitched> {
        use crate::data::accounts;
        let act = crate::data::Act::Switch;
        let next = accounts::next_open(&self.pool, &self.on, passed, |n| {
            account_said(&self.root, &self.found.accounts, n, self.now)
        })
        .map_err(|no| {
            if passed.is_empty() {
                no
            } else {
                no.because(|why| format!("{why}; to log in, {}", log_in(passed)))
            }
        })?;
        let live = || {
            crate::data::named_front(&self.named).map(|()| self.named.clone()).map_err(|no| {
                no.refused(act, pane)
                    .because(|why| format!("{pane}'s account was not switched: {why}"))
            })
        };
        let unread = |why: String| Refused::front_unknown(act, pane, format!("{pane}'s {why}"));
        let way = switch_way(&next, self.login.as_deref(), &self.mark, &self.said, live, unread)?;
        let way = token_kept(way, &next).map_err(|why| bad_token(why, &next))?;
        Ok((next, way))
    }

    /// `Ok` when a restart asked by `by` may end the pane's shell, else why not: by hand not while
    /// the claude its hooks named is not in front ([`named_front`](crate::data::named_front)), which
    /// the draft gate asks for auto mode, and never one in a sandbox (#3037, #3043),
    /// nor a shell that holds another agent (#2975).
    fn free(&self, pane: &str, by: Asker) -> Result<(), Refused> {
        use crate::data::agents::{APART, mark_apart};
        let act = crate::data::Act::Switch;
        if mark_apart(&self.named, &self.pid) {
            return Err(apart(pane, APART.into()));
        }
        if matches!(by, Asker::Person { .. }) {
            crate::data::named_front(&self.named).map_err(|no| no.refused(act, pane))?;
        }
        crate::data::alone(pane, act, &self.pid)
    }
}

/// #2671: what the switch's first pick for `pane` loses when it restarts its claude ([`Loses`]), or `None` when it does not, by the switch's own read
/// and pick ([`Read::pick`]), so the board's `m` asks exactly where the switch wants a yes. A
/// read or pick that fails is no restart, nor is a pane that a restart leaves ([`Read::free`]): the switch then refuses with why, and a question would
/// ask about nothing. A restart onto a later account, after one claude says is not logged in, is a
/// restart too, so the first pick decides.
pub(crate) fn restarts(pane: &str) -> Option<Loses> {
    let found = crate::data::accounts::read().ok()?;
    let root = kept_root(&found.accounts).ok()?;
    let restarting = crate::data::restart_read(pane, &found.accounts).ok()??;
    let read = Read::new(&restarting.pane, found, root, restarting.on.clone(), restarting.login.clone()).ok()?;
    let (next, way) = read.pick(pane, &[]).ok()?;
    if matches!(way, Way::Mod | Way::Clear) || read.free(pane, Asker::Person { yes: Default::default() }).is_err() {
        return None;
    }
    let (_, set) = account_run(&read.found, &next).ok()?;
    Some(Loses::of(&conversation_under(pane, &restarting, &next, set.unwrap_or_default())))
}

/// #2986: `accounts switch %N`'s words after the pane ([`switch_flags`]), its `--seen` value
/// `<account>:<claude>`, the claude as [`claude_id`](crate::data::claude_id) names it, taken apart:
/// a claude with no session id yet has none between the two `/`. `None` for a value of another shape.
fn switch_words(rest: &[&str]) -> Option<(Vec<crate::data::Seen>, crate::data::Yes)> {
    use crate::data::Seen;
    let (seen, yes) = switch_flags(rest, true)?;
    let Some(seen) = seen else { return Some((Vec::new(), yes)) };
    let (account, claude) = seen.split_once(':')?;
    let (pid, _) = claude.split_once('/')?;
    let named = !account.is_empty() && !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit());
    named.then(|| (vec![Seen::Pressed(account.to_string()), Seen::Claude(claude.to_string())], yes))
}

/// #2671: `accounts switch %N`'s flags after the pane, and `resume restart %N`'s:
/// `--seen <value>`, which its caller checks (an account and a claude for the switch, a claude for
/// the restart), then a plain `--yes` for all of [`Yes`], or any of `--yes=text`, `--yes=background`
/// (#2673) and `--yes=dropped`, and for the `switch` `--yes=conversation` (#2902), each at most once
/// and in any order. `None` for any other words, another `--yes=` value included.
///
/// [`Yes`]: crate::data::Yes
pub(crate) fn switch_flags<'a>(rest: &[&'a str], switch: bool) -> Option<(Option<&'a str>, crate::data::Yes)> {
    use crate::data::Yes;
    let (seen, words) = match rest {
        ["--seen", acct, words @ ..] => (Some(*acct), words),
        words => (None, words),
    };
    if words == ["--yes"] {
        let all = Yes {
            text: true,
            background: true,
            dropped: true,
            conversation: true,
        };
        return Some((seen, all));
    }
    let mut yes = Yes::default();
    for w in words {
        let said = match *w {
            "--yes=text" => &mut yes.text,
            "--yes=background" => &mut yes.background,
            "--yes=dropped" => &mut yes.dropped,
            "--yes=conversation" if switch => &mut yes.conversation,
            _ => return None,
        };
        if std::mem::replace(said, true) {
            return None;
        }
    }
    Some((seen, yes))
}

/// #1817: what [`accounts_switch`] did: the account the pane moved to, its label, and for a
/// restart why it did not go through the account mod, and the line that says what it did. #2696:
/// the accounts it passed over as not logged in, in the pool's order.
struct Moved {
    to: String,
    label: String,
    restart: Option<String>,
    said: String,
    passed: Vec<String>,
}

/// What a switch says when tmux did not answer its write or the look after it.
const MAYBE: &str = "the account may have changed, tmux didn't answer. See the board, then try again";

/// #2695: why [`accounts_switch`] moved nothing: its tmux write's error in `Write`, which may be
/// one tmux did not answer and may still make, or any other refusal in `Not`. `resume restart`
/// takes it from [`gated_launch`] (#2671).
pub(crate) enum Unswitched {
    Write(crate::data::WriteError),
    Not(Refused),
    /// #2774: the switch wrote the bill but could not read it back, so the pane may have moved, as
    /// for a write tmux did not answer: exit 4, and no caller words it as nothing moved.
    Unsure(Refused),
    /// #2673: auto mode's restart the draft gate left, or #2838's hold after a turn that ended in an
    /// error, or a pane whose shell holds another agent or that has no loaded mark (#2975), why, and the claude of the spent mark, which [`auto_move`] writes: the
    /// draft gate's [`spent_claude`], or for the hold the claude the switch read.
    Left(String, Option<String>),
    /// The last look right before the write found the pane changed since the switch read it. Another
    /// run of auto mode may have marked it since, so its spent mark stays as it is.
    Changed(Refused),
}

impl<T: Into<Refused>> From<T> for Unswitched {
    fn from(no: T) -> Unswitched {
        Unswitched::Not(no.into())
    }
}

impl std::fmt::Display for Unswitched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unswitched::Write(e) => std::fmt::Display::fmt(e, f),
            Unswitched::Not(no) | Unswitched::Unsure(no) | Unswitched::Changed(no) => f.write_str(&no.why),
            Unswitched::Left(why, _) => f.write_str(why),
        }
    }
}

impl Unswitched {
    /// `accounts switch`'s exit for it: 4 for a write tmux did not answer and for a bill it could
    /// not read back, each of which may still have moved the pane, 1 for the rest.
    pub(crate) fn exit(&self) -> i32 {
        match self {
            Unswitched::Write(crate::data::WriteError::Late(_)) | Unswitched::Unsure(_) => 4,
            Unswitched::Write(crate::data::WriteError::Refused(_)) | Unswitched::Not(_) | Unswitched::Left(..) | Unswitched::Changed(_) => {
                1
            }
        }
    }

    /// The line a caller says for it: [`WriteError::refused_as`](crate::data::WriteError::refused_as)
    /// for a write, its words as they are for [`Unswitched::Unsure`], which may have moved the
    /// pane, and `refused`'s words, given the reason, for the rest.
    fn refused_as(self, refused: impl FnOnce(String) -> String) -> String {
        match self {
            Unswitched::Write(e) => e.refused_as(refused),
            Unswitched::Unsure(no) => no.why,
            Unswitched::Not(no) | Unswitched::Changed(no) => refused(no.why),
            Unswitched::Left(why, _) => refused(why),
        }
    }

    /// It for the person who asked, `not` what did not happen, for a write tmux refused.
    pub(crate) fn refused(self, not: &str) -> Refused {
        match self {
            Unswitched::Write(e @ crate::data::WriteError::Late(_)) => Refused::new(e.to_string(), MAYBE),
            Unswitched::Write(e) => Refused::see_log(e.to_string(), format!("{not}, tmux refused it")),
            Unswitched::Not(no) | Unswitched::Unsure(no) | Unswitched::Changed(no) => no,
            // auto mode's own, which its log says
            Unswitched::Left(why, _) => Refused::new(why.clone(), why),
        }
    }
}

/// #1817: how [`accounts_switch`] moves a pane to account `next`.
#[derive(Debug, PartialEq)]
enum Way {
    /// The account mod sends the pane's model requests on `next`'s token.
    Mod,
    /// `next` is the pane's own login account: the bill goes.
    Clear,
    /// The restart, with why the account mod cannot take the switch.
    Restart(String),
    /// The restart too, with why: the pane has no loaded mark of its claude. Auto mode leaves it
    /// ([`unmarked_left`]).
    Unmarked(&'static str),
}

/// #1817: `next`'s token file at [`path_for`](accounts_token::path_for), and why the account mod would
/// refuse it, by the one rule on its metadata that the mod asks too ([`kept`](accounts_token::kept),
/// #2334). No token is read. Err when no config folder names the path.
fn token_of(next: &str) -> Result<(String, Option<String>), String> {
    use crate::data::accounts;
    if let Some(why) = accounts::renamed(&accounts::folder_of(&accounts::home()?, next)) {
        return Err(why);
    }
    let file = accounts_token::path_for(next)?;
    let why = accounts_token::kept(&file)
        .err()
        .map(|why| format!("{next}'s setup-token file at {} is refused: {why}", crate::store::shown(&file)));
    let file = file.into_os_string().into_string();
    Ok((file.map_err(|f| format!("{}: not UTF-8", f.display()))?, why))
}

/// #1817: `way`, but a [`Way::Mod`] onto `next` restarts when the account mod would refuse
/// `next`'s token file ([`token_of`]), as the mod would refuse the bill
/// at the pane's next prompt and that prompt would be lost.
fn token_kept(way: Way, next: &str) -> Result<Way, String> {
    if way != Way::Mod {
        return Ok(way);
    }
    Ok(token_of(next)?.1.map_or(Way::Mod, Way::Restart))
}

/// #2331: why a switch restarts a pane whose account mod is marked `held`.
const GUARD: &str = "Claude Code's built-in guard keeps the account mod off this pane's model requests";

/// #2290: why a switch restarts a pane whose loaded mark names a claude other than the one it runs.
const NOT_ITS: &str = "its claude is not the one that loaded the account mod";

/// #1817: the way a switch to `next` goes for a pane whose login account is `login`, off what
/// the account mod wrote through agent-state's `account-mod`: `mark`, `@cockpit_bill_mod`, and
/// `said`, `@cockpit_bill_said`. A refusal in `said` (`refused <account> <why>`) restarts and
/// names it, and one that names no reason is an error that names `@cockpit_bill_said`, which
/// agent-state never writes. A mod marked `loaded` takes the switch, or drops the bill when `next`
/// is the login. A mod marked `held` gets none of the pane's model requests, as Claude Code's
/// built-in guard keeps them from it, and it restarts and says so (#2331). No mark is a claude
/// without the mod, and it restarts.
///
/// #2290: a loaded mark names the claude it was written for, `loaded <pid>:<start>`, the claude
/// the account mod runs in ([`claude_main`], #2646), and holds only while `live`, the pane's
/// claude now ([`named_front`](crate::data::named_front)), is that one. A claude that crashed fires no
/// SessionEnd, so its mark stays, and a new claude in the pane is another process: it restarts
/// ([`NOT_ITS`]). A bare `loaded`, written before the mark named its claude, is no mark. `live`
/// is read only for a loaded mark, and a read that fails is the switch's error: it cannot tell.
/// `unread` makes the refusal of what the mod said when it cannot be read.
fn switch_way(
    next: &str,
    login: Option<&str>,
    mark: &str,
    said: &str,
    live: impl FnOnce() -> Result<String, Refused>,
    unread: impl FnOnce(String) -> Refused,
) -> Result<Way, Refused> {
    if let Some(r) = said.strip_prefix("refused ") {
        let (bill, why) = r
            .split_once(' ')
            .filter(|(_, why)| !why.is_empty())
            .ok_or_else(|| unread(format!("@cockpit_bill_said reads \"{said}\", a refusal that names no reason")))?;
        return Ok(Way::Restart(format!("the account mod refused {bill}'s token: {why}")));
    }
    if let Some(its) = crate::data::loaded_claude(mark) {
        return Ok(if live()? != its {
            Way::Unmarked(NOT_ITS)
        } else if login == Some(next) {
            Way::Clear
        } else {
            Way::Mod
        });
    }
    Ok(match mark {
        "held" => Way::Restart(GUARD.to_string()),
        _ => Way::Unmarked("its claude has not loaded the account mod"),
    })
}

/// #1604: [`accounts_auto`], its error also logged, as agent-state's `account-auto` runs it with
/// its output dropped. Exit 1 for an
/// `@cockpit_switch` it does not know or that tmux does not answer, and for accounts it cannot
/// read.
fn auto_logged(pane: &str, limit: bool, managed: &Path) -> Result<(), String> {
    accounts_auto(pane, limit, managed).inspect_err(|e| crate::data::log(&format!("accounts auto {pane}: {e}")))
}

/// #1604: [`accounts_auto_all`] for the closing edge kept for account `name`
/// ([`due`](crate::data::accounts::due), #2952), as agent-state's `account-auto-all` runs it. It
/// takes the edge first, and with none kept, or another run ahead of it, it moves nothing and exits
/// 0, so a start made twice runs once. An error is on stderr and in the log, and puts the edge
/// back, for the status line to try again a minute on. The exit is then 5 the first time, which
/// agent-state says on the client, and 1 once a failure of the edge was said. 1 too for a name that
/// is no account, and when the accounts or the state folder cannot be read. A run that dies after
/// it took the edge leaves none.
fn auto_all_main(name: &str, managed: &Path) -> i32 {
    use crate::data::accounts::{self, due};
    let failed = |e: String| {
        crate::data::log(&format!("accounts auto-all {name}: {e}"));
        stderr_note(&e);
    };
    let root = accounts::read().and_then(|found| {
        if !found.accounts.iter().any(|(n, _)| n == name) {
            return Err(found.with_pool_note(format!("{name:?} is not an account")));
        }
        kept_root(&found.accounts)
    });
    let root = match root {
        Ok(root) => root,
        Err(e) => {
            failed(e);
            return 1;
        }
    };
    let Some(taken) = due::take(&root, name) else {
        crate::data::log(&format!("accounts auto-all {name}: no closing edge waits, so nothing moved"));
        return 0;
    };
    let Err(e) = accounts_auto_all(name, managed) else {
        return 0;
    };
    failed(e);
    if let Err(e) = due::write(&root, name, due::Due::new(crate::data::sessions::now(), true)) {
        failed(e);
    }
    if taken.told { 1 } else { 5 }
}

/// #1604: auto mode at a turn's end: [`auto_pane`] for `pane` while `@cockpit_switch` is `auto`
/// ([`switch_mode`](crate::data::accounts::switch_mode)). agent-state runs this at each end of a
/// turn of the pane's own claude, `done` or `error`, through `account-auto`. Unset or `key`, the
/// switch is the board's `m` alone, and nothing happens here.
fn accounts_auto(pane: &str, limit: bool, managed: &Path) -> Result<(), String> {
    if crate::data::accounts::switch_mode()? {
        auto_pane(pane, limit, managed, &mut Logins::new())?;
    }
    Ok(())
}

/// #1604: auto mode at an account's closing edge. The status line starts it, through agent-state's
/// `account-auto-all`, when the reading it keeps closes account `name`. With `@cockpit_switch
/// auto`, each pane the board names that account for ([`agents_on`](crate::data::agents_on)) goes
/// through [`auto_pane`], as at a turn's end: an idle one moves, and the switch's gate refuses a
/// busy one, which its own turn end moves later. An error of [`auto_pane`] is the accounts' or
/// the kept readings', the same for every pane, so the first one ends the run. #2696: the run
/// asks each account's login once ([`Logins`]), so it waits at most
/// [`PICK_WAIT`](crate::data::accounts::PICK_WAIT) for each account it picks.
fn accounts_auto_all(name: &str, managed: &Path) -> Result<(), String> {
    if crate::data::accounts::switch_mode()? {
        let mut asked = Logins::new();
        for pane in crate::data::agents_on(name)? {
            auto_pane(&pane, false, managed, &mut asked)?;
        }
    }
    Ok(())
}

/// #1604: auto mode for one pane. `pane`'s claude moves to the next open account when its own
/// account, as the board names it ([`account_bill_at`](crate::data::account_bill_at)), is closed by
/// its kept reading or its plan limit, as [`account_said`] reads them for the switch's own pick
/// ([`Said::closed`](crate::data::accounts::Said::closed)). The move is [`accounts_switch`]'s,
/// with each of its refusals. A pane the board names no account for, `?` included, stays with
/// nothing logged. A reading it cannot read, or that is no reading,
/// is logged, as the switch cannot tell whether that account is open either, and the pane stays.
/// One that does not close the account stays with nothing logged, but with `limit`, the turn's
/// StopFailure said `rate_limit`, it logs what the reading said: no run has shown whether the
/// reading reaches 100% before a turn fails on the limit. A move is logged and shown on tmux's
/// client as `cockpit: <label> moved from <a> to <b>: <a> closed <d>`, with `, restarted: <why>`
/// after it when the move took the restart, each `#` doubled for tmux
/// ([`shown_text`](crate::pick::shown_text)), and why it copied no trust is logged. #2696: the
/// accounts the switch passed over as not logged in follow ([`passed_words`]). A refusal logs
/// the switch's reason. Neither is an error. `asked` is the run's logins ([`Logins`]).
///
/// #2673: then one tmux call writes the pane's spent mark ([`SPENT`](crate::data::SPENT)), twice
/// with -q. [`auto_move`]'s mark, when the draft gate or the hold after an error (#2838) left the pane,
/// goes behind an if-shell that the pane still holds the bill auto mode read when it decided
/// ([`spent_test`]), and its other branch unsets the mark: a person who moved the claude through the
/// account mod since has put it on an open account. A pane that changed since the run read it keeps
/// the mark it has ([`Unswitched::Changed`]). Any other outcome unsets the mark with no test.
/// A write tmux refuses or does not answer is logged, one it did not answer in 2 s under the mark's
/// name as late, as it may still land ([`WriteError::named_as`](crate::data::WriteError::named_as),
/// #2695).
fn auto_pane(pane: &str, limit: bool, managed: &Path, asked: &mut Logins) -> Result<(), String> {
    let spent = crate::data::SPENT;
    let args: Vec<String> = match auto_move(pane, limit, managed, asked)? {
        Spent::Keep => return Ok(()),
        Spent::Unset => crate::data::twice_q(pane, &[(spent, None)]).into_iter().map(String::from).collect(),
        Spent::Mark(mark, bill) => {
            let set = format!("set-option -pq -t {pane} {spent} '{mark}'");
            let unset = format!("set-option -pqu -t {pane} {spent}");
            let (test, body, other) = (spent_test(&bill), format!("{set} ; {set}"), format!("{unset} ; {unset}"));
            ["if-shell", "-F", "-t", pane, test.as_str(), body.as_str(), other.as_str()]
                .map(str::to_string)
                .to_vec()
        }
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(e) = crate::data::tmux_write_said(&args) {
        crate::data::log(&format!(
            "accounts auto {pane}: {}",
            e.named_as(spent, |e| format!("tmux did not write {spent}: {e}"))
        ));
    }
    Ok(())
}

/// #2673: the if-shell test that `@cockpit_bill` still reads `bill`, as auto mode read it, the
/// empty one of the login account included. Its `1` is picked after the compare, so a test tmux's
/// format time limit cuts reads "" and takes the other branch, which unsets the mark. `bill` is
/// empty or a listed account's name (`data`'s `billed`), letters, digits, `-` and `_`, so the
/// test's text is closed. tmux splits a compare at its comma before it expands each side
/// (format.c's `format_choose`), so a `,`, `}` or `#` someone set in `@cockpit_bill` by hand is
/// compared as text.
fn spent_test(bill: &str) -> String {
    format!("#{{?#{{==:#{{@cockpit_bill}},{bill}}},1,0}}")
}

/// #2673: what [`auto_move`] leaves of the pane's spent mark: the mark to write, `<end> <claude>`, the
/// end of the closed window as a unix second and the claude the draft mark was read for
/// ([`spent_claude`]) or the hold read, with the bill auto mode read beside the account; none; or the
/// one it has.
enum Spent {
    Mark(String, String),
    Unset,
    Keep,
}

/// #1604: [`auto_pane`]'s move, and what it leaves of the spent mark: one for a restart the draft gate
/// or the hold after an error (#2838) left.
fn auto_move(pane: &str, limit: bool, managed: &Path, asked: &mut Logins) -> Result<Spent, String> {
    use crate::data::{accounts, accounts::Said, log};
    let Some((on, bill)) = crate::data::account_bill_at(pane).filter(|(n, _)| n != accounts::UNSEEN) else {
        return Ok(Spent::Unset);
    };
    let listed = accounts::read()?.accounts;
    let root = kept_root(&listed)?;
    let now = crate::data::sessions::now();
    let said = account_said(&root, &listed, &on, now);
    let left = match (said.closed(), said) {
        (Some(left), _) => left,
        (None, s @ (Said::Unreadable(_) | Said::NotReading(_))) => {
            let why = s.words().unwrap_or_default();
            log(&format!(
                "accounts auto {pane}: account {on}: {why}, so it cannot tell whether {on} is closed, and it stays"
            ));
            return Ok(Spent::Unset);
        }
        (None, s) => {
            if limit {
                let what = s.words().unwrap_or_else(|| "a window open".into());
                log(&format!(
                    "accounts auto {pane}: the turn failed on rate_limit, but the kept reading does not close {on} ({what}), so it stays"
                ));
            }
            return Ok(Spent::Unset);
        }
    };
    let closed = format!("{on} closed {}", fmt_dur(left));
    let note = |e: &str| log(&format!("accounts auto {pane}: {e}"));
    let stays = |why: Unswitched| {
        log(&format!(
            "accounts auto {pane}: {}",
            why.refused_as(|why| format!("stays, {closed}: {why}"))
        ))
    };
    Ok(match accounts_switch(pane, Asker::Auto, &note, managed, asked, &[], &|_| {}) {
        Ok(Moved {
            to,
            label,
            restart,
            passed,
            ..
        }) => {
            let how = restart.map(|why| format!(", restarted: {why}")).unwrap_or_default();
            let said = format!("cockpit: {label} moved from {on} to {to}: {closed}{how}{}", passed_words(&passed));
            log(&format!("accounts auto {pane}: {said}"));
            let shown = crate::pick::shown_text(&said);
            crate::data::tmux_set(&["display-message", "-t", pane, "-l", shown.as_str()]);
            Spent::Unset
        }
        Err(Unswitched::Left(why, claude)) => {
            stays(Unswitched::Left(why, None));
            claude.map_or(Spent::Unset, |claude| Spent::Mark(format!("{} {claude}", now + left), bill))
        }
        Err(why) => {
            let spent = if matches!(why, Unswitched::Changed(_)) {
                Spent::Keep
            } else {
                Spent::Unset
            };
            stays(why);
            spent
        }
    })
}

/// #1724, #1725: account `name`'s dir in `found`, and the dir its claude runs under: `None` for
/// the account whose dir is Claude Code's default, `~/.claude`, which runs with
/// `CLAUDE_CONFIG_DIR` unset, as the board names that account for a pane whose hooks saw none. Set,
/// Claude Code would look for its global config in that dir and not in home. A name not there is
/// Err, with the pool's read error when it left a folder out
/// ([`with_pool_note`](crate::data::accounts::Found::with_pool_note), #2714).
fn account_run<'a>(found: &'a crate::data::accounts::Found, name: &str) -> Result<(&'a std::path::Path, Option<&'a str>), String> {
    let (_, dir) = found
        .accounts
        .iter()
        .find(|(n, _)| n == name)
        .ok_or_else(|| found.with_pool_note(format!("{name:?} is not an account")))?;
    let text = dir.to_str().ok_or_else(|| format!("{}: not UTF-8", dir.display()))?;
    let default = crate::data::default_config_dir().and_then(|d| std::fs::canonicalize(d).ok());
    Ok((dir, (default.as_ref() != Some(dir)).then_some(text)))
}

/// #1796: why claude cannot start in `dir`, the folder a pane works in, as `accounts start` and
/// `accounts switch` say it: the folder as shown, and that it is gone or can't be entered
/// ([`folder_fault`]). `None` when tmux can enter it.
fn folder_refused(dir: &str) -> Option<String> {
    let why = match folder_fault(dir)? {
        FolderFault::Gone => "is gone",
        FolderFault::NoEntry => "can't be entered",
    };
    Some(format!("{} {why}", crate::store::shown(std::path::Path::new(dir))))
}

/// #1816: main's new trust values into account `name` at `dir`, an account other than main, before
/// claude starts under it ([`trust_from_main`]); main is never written. The start goes on whatever
/// that did, and only why it copied none is said, through `note`: on stderr for a start or a switch
/// by hand ([`stderr_note`]), in the log for auto mode (#1604). A switch copies before its last
/// look at the pane (#2695), so one that look refuses can leave the account trusting folders main
/// already trusts, as its next start would.
fn trust_said(name: &str, dir: &std::path::Path, note: &dyn Fn(&str)) {
    if let Err(e) = trust_from_main(name, dir).copy {
        note(&e);
    }
}

/// #1724, #1725: tmux runs `args`, which start claude for an account ([`start_args`],
/// [`switch_args`]), and what it printed. `Err` when tmux refuses `args` or does not answer
/// ([`tmux_write_said`](crate::data::tmux_write_said)).
fn launch(args: &[String]) -> Result<String, crate::data::WriteError> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    crate::data::tmux_write_said(&args)
}

/// #2673: why the draft gate left a hand restart that wanted the `@panestate` `want` ([`draft_why`]),
/// and what to do: `verb` it once its turn is done for a turn that started, which no yes moves,
/// `switch` for `accounts switch` and `restart` for `resume restart` (#2671), else pass the flags
/// of what `yes` covered and `--yes=text` ([`yes_flags`]), as `--yes=text` alone would drop the
/// rest.
fn hand_left(read: Option<&str>, want: Option<&str>, yes: crate::data::Yes, verb: &str) -> String {
    let why = draft_why(read, want);
    let then = if why == TURN_STARTED {
        format!("{verb} it once it is done")
    } else {
        let need = crate::data::Yes { text: true, ..yes };
        format!("pass {} to restart it anyway", yes_flags(need))
    };
    format!("{why}: {then}")
}

/// #2673: why the draft gate left a pane whose claude started a turn after the switch read it.
const TURN_STARTED: &str = "its turn started when tmux was to restart it";

/// #2838: why auto mode restarts no pane whose turn ended in an error, with the rule.
const ERROR_LEFT: &str =
    "its turn ended in an error, so background work may still run; auto mode restarts no pane after an error, and m restarts it by hand";

/// #2673: why auto mode's restart left a pane ([`draft_why`]), with the rule.
fn draft_left(read: Option<&str>) -> String {
    format!(
        "{}; auto mode restarts no pane that may hold unsent or queued text, and m restarts it by hand",
        draft_why(read, Some(State::Done.as_str()))
    )
}

/// #2975: why auto mode leaves a pane with no loaded mark of its claude, and the claude of its
/// spent mark, from `read` ([`draft_read`]). A restart needs a draft mark that reads `0` for that
/// claude, which only the account mod in it writes. So the mod is there, and the loaded mark is late
/// or failed: the mod writes it again at its next model request, and a restart would end a
/// conversation the switch can keep. Any other draft mark leaves the pane as [`draft_left`] says.
fn unmarked_left(read: Option<&str>) -> (String, Option<String>) {
    if draft_in(read) != crate::data::Draft::Empty {
        return (draft_left(read), spent_claude(read));
    }
    let why = "its account mod runs, but the pane has no loaded mark of it yet; auto mode restarts no claude whose account mod runs, and m restarts it by hand";
    (why.to_string(), named_in(read).map(str::to_string))
}

/// #2673: the claude for the spent mark of a pane auto mode's draft gate left, from `read`
/// ([`draft_read`]) as tmux gave it after the restart's call: its `@cockpit_claude_pid`, when its
/// draft mark does not read `0` for it, as it may hold unsent or queued text. `None` for a mark
/// that reads `0` for its claude (a turn started, or the mark changed back), for a read tmux did
/// not answer, and for a `@cockpit_claude_pid` that is not `<pid>:<start>` in digits
/// ([`split_key`](crate::data::agents::split_key)), as the board shows a mark only for the claude
/// it names.
fn spent_claude(read: Option<&str>) -> Option<String> {
    let named = named_in(read)?;
    (draft_in(read) != crate::data::Draft::Empty && crate::data::agents::split_key(named).is_some()).then(|| named.to_string())
}

/// #2673: `pane`'s draft mark ([`DRAFT`](crate::data::DRAFT)), the claude it is held against, its
/// `@panestate` and its `@cockpit_claude_pid`, joined by `\x1f`, for [`draft_fields`]. The claude is
/// the one the hooks named. It is empty when that one has ended or is not in front
/// ([`named_front`](crate::data::named_front)): one killed in the same shell leaves its mark and its
/// name behind, which agree (#2983), and `@panestate` is that one's, while the claude in front may
/// be in a turn it began before.
fn draft_read(pane: &str) -> Option<String> {
    let read = format!("#{{{}}}\u{1f}#{{@panestate}}\u{1f}#{{@cockpit_claude_pid}}", crate::data::DRAFT);
    let said = crate::data::tmux(&["display-message", "-p", "-t", pane, read.as_str()])?;
    let [mark, state, named] = said.trim_end_matches('\n').split('\u{1f}').collect::<Vec<_>>()[..] else {
        return None;
    };
    let held = if crate::data::named_front(named).is_err() { "" } else { named };
    Some(format!("{mark}\u{1f}{held}\u{1f}{state}\u{1f}{named}"))
}

/// #2673: the mark, the claude it is held against and the state of `read` ([`draft_read`]), or
/// `None` for no answer or fewer fields.
fn draft_fields(read: Option<&str>) -> Option<(&str, &str, &str)> {
    let mut f = read?.split('\u{1f}');
    Some((f.next()?, f.next()?, f.next()?))
}

/// The claude the hooks named, `@cockpit_claude_pid`, in `read` ([`draft_read`]).
fn named_in(read: Option<&str>) -> Option<&str> {
    read?.split('\u{1f}').nth(3)
}

/// #2673: what the switch says when tmux gave no draft mark to read.
const NO_DRAFT_WORD: &str = "tmux did not say whether it holds unsent or queued text";

/// #2673: why a restart could lose unsent or queued text in a pane whose draft mark is `mark` and
/// whose claude is `claude`, as [`draft_of`](crate::data::draft_of) reads them. None for a `0` of
/// its claude. A `1` is unsent or queued text. None is a claude without the account mod's draft
/// mark, where nobody can tell (the owner ruled on 2026-12-24 that auto mode leaves such a pane,
/// and `m` asks). A `0` with another claude than
/// the one in front, in the mark or as the one the hooks named, tells nothing of that one.
fn unsent_why(mark: &str, claude: &str) -> Option<String> {
    use crate::data::Draft;
    let nobody = "so nobody can tell whether it holds unsent or queued text";
    Some(match crate::data::draft_of(mark, claude) {
        Draft::Empty => return None,
        Draft::Typed => "it holds unsent or queued text".to_string(),
        Draft::Other => format!("its draft mark or its state is from another claude than the one in front, {nobody}"),
        Draft::Unknown if mark.is_empty() => format!("its claude has no draft mark from the account mod, {nobody}"),
        Draft::Unknown => format!("its draft mark reads {mark:?}, not 0 or 1 and a claude"),
    })
}

/// #2673: why the draft gate left a pane, from `read` as tmux gave it after the restart's call
/// printed [`LEFT`](crate::data::LEFT): [`unsent_why`], and for a mark that reads `0` for its
/// claude, a turn started since the switch read the pane when `@panestate` is not what the gate
/// wanted (`want`, as [`when_no_draft`](crate::data::when_no_draft) takes it: `None` for done or
/// error), else a mark that changed back, or a test tmux's format time limit cut, in that call.
fn draft_why(read: Option<&str>, want: Option<&str>) -> String {
    let Some((mark, claude, state)) = draft_fields(read) else {
        return NO_DRAFT_WORD.to_string();
    };
    unsent_why(mark, claude).unwrap_or_else(|| {
        let held = want.map_or(state == "done" || state == "error", |w| state == w);
        if held {
            "its draft mark did not read 0 for its claude when tmux was to restart it".to_string()
        } else {
            TURN_STARTED.to_string()
        }
    })
}

/// #2673: why the switch by hand asks before it restarts a pane read as `read` ([`draft_read`]):
/// [`unsent_why`], or that tmux gave no mark to read. None for a `0` of its claude: no unsent or
/// queued text.
fn restart_asks(read: Option<&str>) -> Option<String> {
    draft_fields(read).map_or_else(|| Some(NO_DRAFT_WORD.to_string()), |(mark, claude, _)| unsent_why(mark, claude))
}

/// #2673: what the board's `m` asks about `pane`'s unsent or queued text, by one read of its draft
/// mark ([`draft_read`], [`draft_in`]).
pub(crate) fn draft_now(pane: &str) -> crate::data::Draft {
    draft_in(draft_read(pane).as_deref())
}

/// #2673: [`draft_of`](crate::data::draft_of) of `read` ([`draft_read`]). A read tmux did not
/// answer, as on a busy machine, or one with fewer fields, is
/// [`Draft::Unknown`](crate::data::Draft): nobody can tell, so `m` asks.
fn draft_in(read: Option<&str>) -> crate::data::Draft {
    draft_fields(read).map_or(crate::data::Draft::Unknown, |(mark, claude, _)| crate::data::draft_of(mark, claude))
}

/// #1604: a note an `accounts` verb run by hand says on stderr, as [`accounts_main`] says its
/// error.
fn stderr_note(e: &str) {
    crate::out::err_line(format_args!("cockpit-tui: accounts: {e}"));
}

/// #1724: the window `pane` is in, tmux's folder for it and its `@cockpit_dir`, which
/// [`crate::data::pane_work`] takes for a pane that is no agent's (#2467), `Ok(None)` when it is not there, or why that can't be told.
/// A window field that is no window id ([`crate::board::is_window_id`]) is refused with what it held
/// (#2537). `@cockpit_dir` comes last: a value set by hand may hold anything.
fn pane_at(pane: &str) -> Result<Option<(String, String, String)>, String> {
    let fmt = "#{window_id}\u{1f}#{pane_current_path}\u{1f}#{@cockpit_dir}";
    let at =
        crate::data::tmux(&["display-message", "-p", "-t", pane, fmt]).ok_or_else(|| format!("{pane}: {}", crate::data::ROW_UNREAD))?;
    let Some((w, rest)) = at.trim_end_matches('\n').split_once('\u{1f}').filter(|(w, _)| !w.is_empty()) else {
        return Ok(None);
    };
    if !crate::board::is_window_id(w) {
        return Err(format!("tmux named no window for {pane}: {w:?}"));
    }
    let (c, d) = rest.split_once('\u{1f}').unwrap_or((rest, ""));
    Ok(Some((w.to_string(), c.to_string(), d.to_string())))
}

fn not_there(pane: &str) -> String {
    format!("{pane} is not there")
}

/// #1815: a new account. `~/.claude-<name>` is made ([`named_folder`](crate::data::accounts::named_folder)), or with no
/// name the next `~/.claude-<N>` ([`next_folder`](crate::data::accounts::next_folder)), and a window after `pane`'s that logs
/// claude in under it ([`add_args`]), then runs the board's command, which the plugin keeps in
/// `@cockpit_tui_cmd`, with the folder's mark
/// ([`made_mark`](crate::data::accounts::made_mark)) as it was made. When tmux refuses the window
/// the folder goes again. When tmux does not answer, the window may still open and
/// log in under the folder, so it stays and the error names it (#2695).
fn accounts_add(pane: &str, name: Option<&str>) -> Result<(), String> {
    use crate::data::accounts::{named_folder, next_folder, unmake};
    let home = crate::data::accounts::home()?;
    let (win, _, _) = pane_at(pane)?.ok_or_else(|| not_there(pane))?;
    let cmd = crate::data::global_option("@cockpit_tui_cmd")?;
    if cmd.is_empty() {
        return Err("@cockpit_tui_cmd is not set, which the plugin sets as it loads".into());
    }
    let (n, dir) = match name {
        Some(name) => (name.to_string(), named_folder(&home, name)?),
        None => next_folder(&home)?,
    };
    let opened = dir
        .to_str()
        .ok_or_else(|| format!("{}: not UTF-8", dir.display()))
        .and_then(|d| {
            let mark = crate::data::accounts::made_mark(&dir)?;
            add_args(&win, &home, &n, d, &mark, &crate::panel::request::claude_path(), &cmd)
        })
        .map_err(crate::data::WriteError::Refused)
        .and_then(|args| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::data::tmux_write_said(&args).map_err(|e| e.map_refused(|said| format!("tmux opened no window to log in: {said}")))
        });
    match opened {
        Ok(_) => Ok(()),
        Err(e @ crate::data::WriteError::Late(_)) => Err(format!(
            "{e}. {} is kept for its login. If no Add account window opens, nobody is logged in there and it is safe to remove",
            crate::store::shown(&dir)
        )),
        Err(e) => {
            unmake(&dir); // the error says what failed
            Err(e.to_string())
        }
    }
}

/// #1815, #1817: new-window's arguments for account `n`'s login: after window `win`, named `add
/// account <n>`, in `home` (`#` doubled), running `board`, the board's command as the shell reads
/// it, on `accounts login <dir> <mark>` ([`accounts_login`]), which runs the login and outlives it.
/// `mark`, the folder as it was made, lets it remove the folder. `claude` is refused here as
/// [`run_under`](crate::data::accounts::run_under) refuses it, so that no window opens for a login
/// that cannot start.
pub fn add_args(win: &str, home: &str, n: &str, dir: &str, mark: &str, claude: &str, board: &str) -> Result<Vec<String>, String> {
    use crate::msg::sh_quote;
    crate::data::accounts::run_under(Some(dir), claude, None)?;
    let run = format!("exec {board} accounts login {} {}", sh_quote(dir), sh_quote(mark));
    let name = format!("add account {n}");
    let at = crate::branch::fesc(home);
    Ok(
        ["new-window", "-a", "-t", win, "-n", name.as_str(), "-c", at.as_str(), run.as_str()]
            .map(String::from)
            .to_vec(),
    )
}

/// #1817: set by [`on_login_signal`] once a SIGHUP came: the login window is gone.
static HUNG_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// #1817: the pid of the window's claude child, its login or its setup-token, while it is
/// unreaped, which [`on_login_signal`] kills at a SIGHUP; 0 while none runs and from just before
/// its reap on ([`claude_child`]).
static CHILD_PID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// #1817: the login is over, its child reaped or never started. The two phases of a Ctrl-C:
/// before this, it is claude's, and ends the login; from this on, it is the user stopping the add,
/// and sets [`CTRL_C_AFTER_LOGIN`].
static LOGIN_OVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// #1817: a Ctrl-C came once the login was over: [`added_steps`] stops its wait for claude's
/// answer and removes the folder as a login that did not finish, and the setup-token offer
/// ([`setup_token`]) ends with no setup-token.
static CTRL_C_AFTER_LOGIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// #1817: an fd open on /dev/null, read and write, that [`accounts_login`] opens before the login
/// starts, while the terminal still works, and that [`on_login_signal`] puts on stdin, stdout and
/// stderr at a SIGHUP; -1 when it could not be opened.
static NULL_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// #1817: [`accounts_login`]'s handler for SIGINT and SIGHUP. A handler and not SIG_IGN: exec
/// puts a caught signal back to its default in claude, where an ignored one would stay ignored and
/// Ctrl-C would not reach claude's own handling. A SIGHUP sets [`HUNG_UP`] and kills the claude
/// child, the login or the setup-token ([`CHILD_PID`]), with SIGKILL: with no terminal left claude cannot go on, and a SIGTERM it handled slowly
/// or not at all would keep this process waiting with the folder there, the bug this ends. Its
/// steps then ask claude itself whether the folder is logged in. A SIGHUP also puts [`NULL_FD`] on
/// stdin, stdout and stderr, so a line the steps print later, whenever the window closed, goes to
/// /dev/null and does not fail on the closed terminal. A SIGINT once the login is over sets
/// [`CTRL_C_AFTER_LOGIN`]. It stores and loads atomics and calls kill(2) and dup2(2) only, each
/// async-signal-safe (signal-safety(7)); open(2) is not on that list, so the fd is opened before.
extern "C" fn on_login_signal(sig: libc::c_int) {
    use std::sync::atomic::Ordering::SeqCst;
    if sig == libc::SIGHUP {
        HUNG_UP.store(true, SeqCst);
        let null = NULL_FD.load(SeqCst);
        if null >= 0 {
            for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
                // SAFETY: dup2 takes plain integers and touches no memory; null is an fd this
                // process holds open for its whole life.
                unsafe { libc::dup2(null, fd) };
            }
        }
        let pid = CHILD_PID.load(SeqCst);
        if pid > 0 {
            // SAFETY: kill takes plain integers and touches no memory. pid is the claude child, the
            // login or the setup-token, unreaped, as claude_child clears it before the reap, so the
            // number is still the child's.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    } else if sig == libc::SIGINT && LOGIN_OVER.load(SeqCst) {
        CTRL_C_AFTER_LOGIN.store(true, SeqCst);
    }
}

/// #1815, #1817: what the login window runs, on the folder `accounts add` made and its `mark`.
/// `claude auth login` runs under the folder ([`claude_child`]) as this process's child, in its terminal
/// and its process group, so Ctrl-C reaches claude while this process, which catches SIGINT and
/// SIGHUP ([`on_login_signal`]), outlives it. Then each step's line ([`added_steps`]), then
/// `Enter closes this window` and a wait for it, so the window stays to be read. A logged-in
/// account's steps end with the setup-token offer ([`setup_token`]). Ctrl-C closes the window
/// too ([`wait_enter`]). The claude that reads the limits beside the steps ([`limits_once`]) is ended before the window goes. After a SIGHUP, the window closed
/// during the login or during the steps, the steps still run to their end, their lines on
/// /dev/null ([`NULL_FD`]), and the Enter wait ends at once, as stdin on /dev/null gives end of
/// file. /dev/null is opened first, while the terminal works: when it cannot be, the window says
/// so before the login, and a closed window can then still cut the steps short at their next line.
/// 1 when a step failed.
fn accounts_login(dir: &str, mark: Option<&str>, managed: &Path) -> i32 {
    match std::fs::File::options().read(true).write(true).open("/dev/null") {
        Ok(null) => NULL_FD.store(std::os::fd::IntoRawFd::into_raw_fd(null), std::sync::atomic::Ordering::SeqCst),
        Err(e) => stderr_note(&format!(
            "/dev/null cannot be opened, so closing this window before the steps end can cut them short: {e}"
        )),
    }
    // login's waitid returns at a SIGHUP
    crate::panics::catch_signals(&[libc::SIGINT, libc::SIGHUP], on_login_signal);
    if let Err(e) = claude_child(dir, "auth login", "the login") {
        stderr_note(&e);
    }
    LOGIN_OVER.store(true, std::sync::atomic::Ordering::SeqCst);
    let over = std::sync::atomic::AtomicBool::new(false);
    let failed = std::thread::scope(|s| {
        let failed = added_steps(dir, mark, managed, &|name, dir| {
            let (name, dir, over) = (name.to_string(), dir.to_path_buf(), &over);
            s.spawn(move || limits_once(&name, &dir, over));
        });
        crate::out::line("Enter closes this window");
        wait_enter();
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        failed
    });
    i32::from(failed)
}

/// Waits for a line on stdin, its end, or a Ctrl-C ([`CTRL_C_AFTER_LOGIN`]).
fn wait_enter() {
    use std::sync::atomic::Ordering::SeqCst;
    CTRL_C_AFTER_LOGIN.store(false, SeqCst); // one from a step before is not for this wait
    let mut fd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    while !CTRL_C_AFTER_LOGIN.load(SeqCst) {
        // SAFETY: poll writes only into fd. A signal that came just before it is seen 100 ms later.
        let ready = unsafe { libc::poll(&mut fd, 1, 100) };
        if ready > 0 || (ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted) {
            let _ = std::io::stdin().read_line(&mut String::new()); // any answer, or none
            return;
        }
    }
}

/// #1817: `claude <verb>` under `dir` by [`run_under`](crate::data::accounts::run_under)'s
/// words, through `/bin/sh`, which execs it, and a wait for it to end: the window's login, and its
/// setup-token ([`setup_token`]). Its pid goes in [`CHILD_PID`], so a SIGHUP, the window gone,
/// kills it from the handler. A SIGHUP that came before the pid was stored is caught by the check
/// just after the store. The wait is waitid's, which leaves the child unreaped, so the pid stays the
/// child's while the handler can read it; std's wait reaps it once it has ended and the pid is
/// cleared. How it ended, or Err, `what` naming it, when it cannot start.
fn claude_child(dir: &str, verb: &str, what: &str) -> Result<std::process::ExitStatus, String> {
    use std::sync::atomic::Ordering::SeqCst;
    // #2612: the login's sign-in may be kept as an Anthropic profile, so it reads and writes the
    // user's own profile folder
    let run = crate::data::accounts::run_under(Some(dir), &crate::panel::request::claude_path(), None)?;
    let mut child = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("exec {run} {verb}"))
        .spawn()
        .map_err(|e| format!("{what} could not start: {e}"))?;
    CHILD_PID.store(child.id() as libc::pid_t, SeqCst);
    if HUNG_UP.load(SeqCst) {
        let _ = child.kill(); // the hangup came before the store
    }
    loop {
        // SAFETY: waits on this process's own child, writing only into info. WNOWAIT leaves it
        // unreaped.
        let ended = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, child.id(), &mut info, libc::WEXITED | libc::WNOWAIT)
        };
        if ended == 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break;
        }
    }
    // Cleared before the reap, never after: the ended child is a zombie until std's wait reaps it,
    // so its pid cannot go to another process, and a kill from the handler reaches only it. Once
    // reaped, the number is free, and a handler that still read it would signal a stranger.
    CHILD_PID.store(0, SeqCst);
    child.wait().map_err(|e| format!("{what}'s end cannot be read: {e}"))
}

/// #1815: `accounts login`'s steps on `dir`, each saying what it did; whether one failed. A path
/// that is no folder `accounts add` makes is left as it is
/// ([`made_name`](crate::data::accounts::made_name)). Whether the login finished is claude's
/// answer ([`auth_status`](crate::data::accounts::auth_status)), whatever kind of login it is. Not
/// logged in, the folder goes only while it still reads as `mark`, the one this add made
/// ([`made_mark`](crate::data::accounts::made_mark)); a call without that mark removes nothing.
/// It says it checks the login, and for how long, before it waits for that answer (#1817), and
/// only when the check runs. With no answer it stays and no step runs. #2606: settings in the
/// folder, or the managed ones under `managed`, that set an `apiKeyHelper`
/// ([`api_key_helper`](crate::data::accounts::api_key_helper)) are no answer, as claude would
/// answer for the helper's key, and no `auth status` runs. A Ctrl-C while it waits for that answer
/// ([`CTRL_C_AFTER_LOGIN`]) stops the wait and removes the folder on the same terms as a login
/// that did not finish. Logged in, it says so with the login's email, or that it has none
/// ([`login`](crate::data::accounts::login)), and names each other account with the same login
/// ([`same_login`]), removing neither. A config of its own, or another account's, that cannot be
/// read is said, and is a failed step, as the same-login check could not be made. Then it gets
/// the plugin's hooks, then main's trust values
/// ([`trust_from_main`]), with each line that says what that did, and `limits` starts the read of its limits.
fn added_steps(dir: &str, mark: Option<&str>, managed: &Path, limits: &dyn Fn(&str, &Path)) -> bool {
    use crate::data::accounts;
    let say = |e: &str| crate::out::err_line(format_args!("cockpit-tui: accounts: {e}"));
    let shown = crate::store::shown(std::path::Path::new(dir));
    let home = match accounts::home() {
        Ok(h) => h,
        Err(e) => {
            say(&e);
            return true;
        }
    };
    let Some(name) = accounts::made_name(&home, dir) else {
        say(&format!("{shown} is no folder accounts add makes, so it is left as it is"));
        return true;
    };
    let d = std::path::Path::new(dir);
    // #2541: a state folder, and in it the empty folder the check reads profiles from, or the
    // reason there is none, which is the check's no answer
    let status = profiles_none()
        .and_then(|none| accounts::api_key_helper(managed, d).map(|()| none).map_err(String::from))
        .map(|none| accounts::auth_status(Some(d), &crate::panel::request::claude_path(), &none));
    let stopped = || CTRL_C_AFTER_LOGIN.load(std::sync::atomic::Ordering::SeqCst);
    let made_here = || mark.is_some_and(|m| accounts::made_mark(d).is_ok_and(|now| now == m));
    let removed = |why: &str| match std::fs::remove_dir_all(d) {
        Ok(()) => say(&format!("{why}, so no account was added and {shown} is removed")),
        Err(e) => say(&format!("{why}, and {shown} cannot be removed: {e}")),
    };
    if status.is_ok() {
        crate::out::line(format_args!(
            "checking the login with claude auth status (up to {} s; Ctrl-C cancels)",
            accounts::STATUS_WAIT.as_secs()
        ));
    }
    match status.and_then(|s| accounts::auth_said(s, accounts::STATUS_WAIT, || !stopped())) {
        Ok(true) => {}
        Ok(false) if made_here() => {
            removed("the login did not finish");
            return true;
        }
        Err(_) if stopped() && made_here() => {
            removed("stopped by Ctrl-C");
            return true;
        }
        Ok(false) => {
            say(&format!(
                "the login is not finished: {shown} is not logged in, and it stays, as the mark of the Add account that made it did not come with this call"
            ));
            return true;
        }
        Err(e) => {
            say(&format!(
                "no word on whether {shown} is logged in, as {e}, so it is left as it is and no step ran"
            ));
            return true;
        }
    }
    let mut failed = false;
    let home = std::path::Path::new(&home);
    let mut who = None;
    match accounts::login(&accounts::account_config(home, name, d)) {
        Ok(Some(l)) => {
            let email = crate::pick::clean(&l.email);
            crate::out::line(format_args!("account {name} is logged in as {email}, its folder {shown}"));
            who = Some(email.clone());
            match same_login(home, name, &l) {
                Ok(others) => {
                    for OtherLogin { name: m, same } in others {
                        match same {
                            Ok(true) => crate::out::line(format_args!(
                                "account {m} has the same login ({email}, same organization); both folders stay. If you didn't mean to add it twice, remove {shown}."
                            )),
                            Ok(false) => {}
                            Err(why) => {
                                say(&format!("cannot tell whether account {m} has the same login: {why}"));
                                failed = true;
                            }
                        }
                    }
                }
                Err(e) => {
                    say(&format!("cannot tell whether another account has the same login: {e}"));
                    failed = true;
                }
            }
        }
        Ok(None) => crate::out::line(format_args!(
            "account {name} is logged in with no account email (an API key or token login), its folder {shown}"
        )),
        Err(why) => {
            say(&format!(
                "account {name} is logged in, but its config could not be read: {why}, its folder {shown}"
            ));
            failed = true;
        }
    }
    match install_hooks(d) {
        Ok(()) => crate::out::line("its hooks are installed"),
        Err(e) => {
            say(&e);
            failed = true;
        }
    }
    let trust = trust_from_main(name, d);
    if let Some(seen) = &trust.seen {
        crate::out::line(seen);
    }
    match trust.copy {
        Ok(line) => crate::out::line(line),
        Err(e) => {
            say(&e);
            failed = true;
        }
    }
    // after the trust's copy, as this claude writes the same .claude.json
    limits(name, d);
    setup_token(name, dir, who.as_deref());
    failed
}

/// Reads the limits of the new account `name` once, beside the window's other steps, so that the accounts picker has
/// them. It says nothing: the picker asks again and says why. It ends its claude once `over` is set or the window hung up.
fn limits_once(name: &str, dir: &Path, over: &std::sync::atomic::AtomicBool) {
    use std::sync::atomic::Ordering::SeqCst;
    let var = |k: &str| std::env::var(k).ok();
    if let Ok(root) = crate::msg::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref()) {
        let go = || !over.load(SeqCst) && !HUNG_UP.load(SeqCst);
        let _ = crate::data::accounts::usage::ask(&root, name, Some(dir), &crate::panel::request::claude_path(), go);
    }
}

/// #1817: the setup-token step of a window whose account is logged in, offered and skipped by
/// default. On `y` it says whose sign-in to use, the login's `email` or the account's, runs
/// `claude setup-token` under the folder `dir` ([`claude_child`]), then takes the paste through
/// the capture's own flow ([`keep`](accounts_token::keep)) into account `name`'s token file. A
/// paste that is not one setup-token is asked once more; an empty one, a second refusal or any
/// other end keeps nothing, and says how to keep one later. A setup-token that does not end with
/// exit 0 asks for no paste. Once it ran, the token it drew goes from the screen and the window's
/// tmux history ([`clear_window`]), and so does each tmux buffer that holds exactly the kept token
/// ([`drop_token_buffers`]). None of this fails the window: its lines are fixed words, none holds
/// a byte of the paste, and the token goes to its file alone. The offer's answer is no secret, so it
/// shows as it is typed ([`shown_line`](crate::backend::shown_line)). One that is neither a yes nor a no
/// is asked once more. Ctrl-C there, or during the steps before it, ends it with no setup-token run, and
/// a read that fails is said. In each of these cases a token may have been pasted too early, so the screen
/// and the history are cleared, and what is left of the paste is dropped. After a hangup ([`HUNG_UP`]) no
/// answer counts. [`claude_child`] kills a setup-token started after a hangup, and a
/// paste read as the window closed writes nothing.
fn setup_token(name: &str, dir: &str, email: Option<&str>) {
    use std::sync::atomic::Ordering::SeqCst;
    let later = || {
        crate::out::line(format_args!(
            "no setup-token kept; run \"$TMUX_COCKPIT_DIR\"/bin/cockpit-tui accounts token {name} later to keep one"
        ))
    };
    let mut wrong = false;
    loop {
        crate::out::print(format_args!(
            "Keep a setup-token for account {name}, for a switch through the account mod? Type y and Enter to start, or only Enter to skip: "
        ));
        let answer = crate::backend::shown_line(libc::STDIN_FILENO, OFFER_CAP, || CTRL_C_AFTER_LOGIN.load(SeqCst));
        if HUNG_UP.load(SeqCst) {
            return later();
        }
        let word = answer.map(|a| String::from_utf8_lossy(&a).trim().to_lowercase());
        match word.as_deref() {
            Ok("y" | "yes") => break,
            Ok("" | "n" | "no") => return later(),
            _ => {}
        }
        // Anything else may be a token, or the first line of a paste that holds one, and it is drawn.
        crate::backend::flush_input();
        match clear_window() {
            Ok(()) => crate::out::line("This window was cleared, in case a token was pasted here."),
            Err(why) => crate::out::line(format_args!("\n{why}; close this window to drop it")),
        }
        if let Err(why) = word {
            if why == crate::backend::INTERRUPTED {
                crate::out::line("the setup-token offer was stopped by Ctrl-C");
            } else {
                crate::out::line(format_args!("the setup-token offer could not be read: {why}"));
            }
            return later();
        }
        if wrong {
            crate::out::line("That wasn't y either, so this step is skipped.");
            return later();
        }
        wrong = true;
        crate::out::line("That wasn't y, so here is the question once more.");
    }
    let who = email.map_or_else(|| format!("account {name}'s login"), str::to_string);
    crate::out::line(format_args!(
        "claude setup-token opens a sign-in link: open it in a private window, signed in as {who}"
    ));
    let (mut said, kept) = match claude_child(dir, "setup-token", "claude setup-token") {
        Ok(st) if st.success() => match accounts_token::path_for(name) {
            Ok(path) => paste(name, &path, || !HUNG_UP.load(SeqCst)),
            Err(why) => (vec![format!("{why}, so no setup-token was asked for")], false),
        },
        Ok(st) => (
            vec![format!(
                "claude setup-token ended with {}, so no setup-token was asked for",
                end_of(st)
            )],
            false,
        ),
        Err(why) => (vec![format!("{why}, so no setup-token was asked for")], false),
    };
    if let Err(why) = clear_window() {
        said.push(format!("{why}; close this window to drop it"));
    }
    for line in said {
        crate::out::line(line);
    }
    if !kept {
        later();
    }
}

/// The bytes of an answer to the setup-token offer. The rest of a longer line is read and dropped, so none
/// is left for the window's Enter read.
const OFFER_CAP: usize = 16;

/// #1817: how a child ended, in a line's words: its exit code, or the signal that ended it.
fn end_of(st: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (st.code(), st.signal()) {
        (Some(code), _) => format!("exit {code}"),
        (None, Some(sig)) => format!("signal {sig}"),
        (None, None) => "no exit code".into(),
    }
}

/// #1817: how many times [`paste`] asks for the setup-token.
const PASTES: u32 = 2;

/// #1817: up to [`PASTES`] pastes of account `name`'s setup-token into `path`, each through the capture's
/// flow ([`keep`](accounts_token::keep)), with `go` asked before anything is written: the lines
/// to say once the screen is clear, and whether a token was kept. A paste that is not one
/// setup-token is said at once and asked once more; an empty paste, another end, or a second
/// refusal keeps nothing. After a keep, each tmux buffer that holds exactly the token goes
/// ([`drop_token_buffers`]).
fn paste(name: &str, path: &std::path::Path, go: impl Fn() -> bool) -> (Vec<String>, bool) {
    use accounts_token::NotKept;
    for ask in 1..=PASTES {
        match accounts_token::keep(name, path, &go) {
            Ok(token) => {
                let mut said = vec![format!("account {name}'s setup-token is kept in {}", crate::store::shown(path))];
                let dropped = drop_token_buffers(&token);
                if dropped.gone > 0 {
                    said.push(format!("removed {} tmux buffers that held the token", dropped.gone));
                }
                if let Some(e) = dropped.late {
                    said.push(format!("a tmux buffer that holds the token: {e}"));
                }
                if let Some(why) = dropped.stopped {
                    said.push(format!("the tmux buffers could not be checked for the token: {why}"));
                }
                return (said, true);
            }
            Err(NotKept::NotOne(why)) if ask < PASTES => {
                crate::out::line(format_args!("{why}, so nothing was written; paste it again"));
            }
            Err(NotKept::Empty) => return (vec![], false),
            Err(why) => return (vec![format!("nothing was written: {why}")], false),
        }
    }
    (vec![], false)
}

/// #1817: the window's screen, then its tmux history, cleared, so a token that `claude setup-token`
/// drew, or that was pasted at the offer, stays in neither: `send-keys -R`, which tmux(1) gives as
/// "-R causes the terminal state to be reset", and which clears the pane's screen, then `clear-history`, in one tmux call, so tmux
/// runs them in that order. The screen goes first, as a tmux with `scroll-on-clear` moves a
/// cleared screen into the history. The pane is the
/// window's own, `TMUX_PANE`, taken only as a pane id ([`is_pane_id`](crate::board::is_pane_id)),
/// since `-t` takes a session name too and would clear that session's active pane; the call is the
/// board's tmux write ([`tmux_write_said`](crate::data::tmux_write_said)). Err is the line that
/// says the screen may stay: the pane's refusal ([`pane_refusal`](crate::board::pane_refusal)), or
/// `the setup-token's screen could not be cleared: <why>` when tmux refuses the call, or the line
/// that says tmux did not answer it, which may still clear the screen.
fn clear_window() -> Result<(), String> {
    let pane = std::env::var("TMUX_PANE").unwrap_or_default();
    if !crate::board::is_pane_id(&pane) {
        return Err(crate::board::pane_refusal(&pane, "the setup-token's screen was not cleared"));
    }
    crate::data::tmux_write_said(&["send-keys", "-R", "-t", &pane, ";", "clear-history", "-t", &pane])
        .map(drop)
        .map_err(|e| e.refused_as(|why| format!("the setup-token's screen could not be cleared: {why}")))
}

/// What [`drop_token_buffers`] did: how many buffers it deleted, the first delete tmux did not
/// answer, which may still land (#2695), and why it could not check every buffer, in tmux's words
/// or, for a listing tmux cut three times, in fixed ones (#2785).
struct Dropped {
    gone: usize,
    late: Option<crate::data::WriteError>,
    stopped: Option<String>,
}

/// #1817: deletes each tmux paste buffer whose text is exactly `token`, as a copy in tmux's copy
/// mode leaves it. Each buffer is read into this process and compared here: no text of one is
/// printed, logged or kept. A buffer that holds the token among other text stays. A delete tmux did
/// not answer may still land, and the other buffers are still checked (#2695). A read that fails, or
/// a delete tmux refuses, stops it, with tmux's words: the buffers not checked may still hold the
/// token.
///
/// #2785: tmux expands each buffer's row once, and its 100 ms format time limit can cut one to an
/// empty line (cmd-list-buffers.c, format.c's `format_expand1`). So each row ends in
/// [`READ_END`](crate::data::READ_END), and a listing with a row cut is read again
/// ([`reread`](crate::data::reread)). After a third cut the buffers named whole in the last
/// listing are still checked, as a token found is a token removed, and `stopped` gives the cut's
/// words ([`cut_words`](crate::data::cut_words)).
fn drop_token_buffers(token: &str) -> Dropped {
    use crate::data::{Parsed, Reread, WriteError};
    let mut d = Dropped {
        gone: 0,
        late: None,
        stopped: None,
    };
    let fmt = format!("#{{buffer_name}}{}", crate::data::READ_END);
    // each answer's whole rows, so the last one's are there after a third cut
    let whole = std::cell::RefCell::new(Vec::new());
    let parse = |out: &str| {
        let rows: Vec<Option<&str>> = out.lines().map(crate::data::unended).collect();
        *whole.borrow_mut() = rows.iter().flatten().map(|b| b.to_string()).collect();
        if rows.iter().all(Option::is_some) {
            Ok(())
        } else {
            Err(Parsed::Cut(crate::data::cut_words("buffer listing")))
        }
    };
    match crate::data::reread(&["list-buffers", "-F", &fmt], "buffer listing", None, parse) {
        Ok(_) => {}
        Err(Reread::Cut(why)) => d.stopped = Some(why),
        Err(Reread::Tmux(e)) => {
            d.stopped = Some(e.to_string());
            return d;
        }
        Err(Reread::Bad(why)) => {
            d.stopped = Some(why);
            return d;
        }
    }
    let names = whole.into_inner();
    for b in names.iter().map(String::as_str) {
        let text = match crate::data::tmux_said(&["show-buffer", "-b", b]) {
            Ok(text) => text,
            Err(e) => {
                d.stopped = Some(e.to_string());
                return d;
            }
        };
        if text != token {
            continue;
        }
        match crate::data::tmux_write_said(&["delete-buffer", "-b", b]) {
            Ok(_) => d.gone += 1,
            Err(e @ WriteError::Late(_)) => {
                d.late.get_or_insert(e);
            }
            Err(e) => {
                d.stopped = Some(e.to_string());
                return d;
            }
        }
    }
    d
}

/// #1817: another account as [`same_login`] found it: its name, and whether its login is the same,
/// or why its global config cannot be read.
struct OtherLogin {
    name: String,
    same: Result<bool, String>,
}

/// #1817: each account under `home` other than `name`, in the list `accounts dirs` prints
/// ([`find`](crate::data::accounts::find)), and whether its login is the same as `login`
/// ([`Login::same`](crate::data::accounts::Login::same)), read from its global config
/// ([`account_config`](crate::data::accounts::account_config)), or why that config cannot be read.
/// Err when the list cannot be read. Like `accounts dirs`, it reads no `@cockpit_pool`
/// ([`no_pool`](crate::data::accounts::no_pool)): a folder only the pool lets in holds no login it
/// could share (#2714).
fn same_login(home: &std::path::Path, name: &str, login: &crate::data::accounts::Login) -> Result<Vec<OtherLogin>, String> {
    use crate::data::accounts;
    let found = accounts::find(home, &accounts::no_pool)?;
    Ok(found
        .accounts
        .into_iter()
        .filter(|(m, _)| m != name)
        .map(|(m, dir)| {
            let same = accounts::login(&accounts::account_config(home, &m, &dir)).map(|o| o.is_some_and(|o| login.same(&o)));
            OtherLogin { name: m, same }
        })
        .collect())
}

/// #1816: what [`trust_from_main`] did. `seen` is the board's word that no claude runs on the
/// account, there when it went on to copy. `copy` is
/// [`copy_trust`](crate::data::accounts::trust::copy_trust)'s line, or why no trust was copied.
struct Trust {
    seen: Option<String>,
    copy: Result<String, String>,
}

/// #1815, #1816: main's trust values into account `name` at `dir`
/// ([`copy_trust`](crate::data::accounts::trust::copy_trust), main's config under `HOME`), once the
/// board can tell that no claude uses it ([`agents_in`](crate::data::agents_in)). While one runs
/// there, or when the board cannot tell, it copies none and says why. The one rule for Add account,
/// `accounts start` and `accounts switch` (#1725).
fn trust_from_main(name: &str, dir: &std::path::Path) -> Trust {
    use crate::data::accounts;
    let not = |why: String| Trust {
        seen: None,
        copy: Err(why),
    };
    match crate::data::agents_in(name) {
        Err(e) => not(format!(
            "the board cannot tell whether a claude runs on account {name}, so no trust was copied: {e}"
        )),
        Ok(on) if !on.is_empty() => not(format!("claude runs on account {name} in {}, so no trust was copied", on.join(" "))),
        Ok(_) => Trust {
            seen: Some(format!(
                "no claude in tmux runs on account {name} as the board sees it; one started outside tmux, or in a pane whose cockpit hooks have not run on it, is not seen"
            )),
            copy: accounts::home().and_then(|home| accounts::trust::copy_trust(std::path::Path::new(&home), dir)),
        },
    }
}

/// The plugin's `install.sh`, found by the plugin's folder that cockpit.tmux puts in
/// TMUX_COCKPIT_DIR, with CLAUDE_CONFIG_DIR set to `dir` when there is one, and its path as shown.
/// It reads no answer.
pub(crate) fn installer(dir: Option<&std::path::Path>) -> Result<(std::process::Command, String), String> {
    let plugin = std::env::var_os("TMUX_COCKPIT_DIR")
        .filter(|v| !v.is_empty())
        .ok_or("TMUX_COCKPIT_DIR is not set, so install.sh is not found")?;
    let script = std::path::Path::new(&plugin).join("install.sh");
    let mut c = std::process::Command::new(&script);
    c.stdin(std::process::Stdio::null());
    if let Some(dir) = dir {
        c.env("CLAUDE_CONFIG_DIR", dir);
    }
    Ok((c, crate::store::shown(&script).to_string()))
}

/// #1815: [`installer`]'s `--hooks` for the account at `dir`. Its lines go to the window.
fn install_hooks(dir: &std::path::Path) -> Result<(), String> {
    let (mut c, shown) = installer(Some(dir))
        .map_err(|e| format!("{e}, and the hooks were not installed: run install.sh --hooks with CLAUDE_CONFIG_DIR set to the folder"))?;
    let st = c.arg("--hooks").status().map_err(|e| format!("cannot run {shown}: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("{shown} --hooks failed, {st}"))
    }
}

/// #2541, #2612: the empty folder the login checks and the starts read Anthropic profiles from,
/// under the state folder this process's `XDG_STATE_HOME` and `HOME` name
/// ([`no_profile`](crate::data::accounts::no_profile)), or why there is none.
fn profiles_none() -> Result<std::path::PathBuf, String> {
    let var = |k: &str| std::env::var(k).ok();
    crate::data::accounts::no_profile(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())
}

/// #1724, #1725: the line a pane runs for account `name`: `claude` under `dir`, or Claude Code's
/// default for `None` ([`run_under`](crate::data::accounts::run_under)), with Anthropic profiles
/// read from the empty folder `none` (#2612), after the pane enters
/// `path` itself ([`in_folder`](crate::resume::in_folder), #1796). When it can't, the pane
/// closes, and its message names the account and the folder: the pane cannot tell a folder that is
/// gone from one it can't enter, so it says both.
fn start_line(name: &str, path: &str, dir: Option<&str>, claude: &str, none: &Path) -> Result<String, String> {
    let run = crate::data::accounts::run_under(dir, claude, Some(none))?;
    let why = format!(
        "cockpit: Claude for {name} didn't start, this folder is gone: {}",
        crate::store::home_path(path)
    );
    Ok(crate::resume::in_folder(path, &why, &run))
}

/// #1724: new-window's arguments for account `name`: after window `win`, in `path` (`#` doubled,
/// as tmux reads `-c` as a format), running [`start_line`].
pub fn start_args(win: &str, name: &str, path: &str, dir: Option<&str>, claude: &str, none: &Path) -> Result<Vec<String>, String> {
    let run = start_line(name, path, dir, claude, none)?;
    let at = crate::branch::fesc(path);
    Ok(["new-window", "-a", "-t", win, "-c", at.as_str(), run.as_str()]
        .map(String::from)
        .to_vec())
}

/// #1725: respawn-pane's arguments that restart `pane` under account `name`: [`start_line`] in its
/// place, in `path` ([`respawn_args`](crate::resume::respawn_args)).
fn switch_args(pane: &str, name: &str, path: &str, dir: Option<&str>, claude: &str, none: &Path) -> Result<Vec<String>, String> {
    let run = start_line(name, path, dir, claude, none)?;
    Ok(crate::resume::respawn_args(pane, path, &run))
}

/// #1603: one line per account in `accounts`, a name and its folder as shown: its name and its
/// folder (#1814), each padded to the longest, then `closed 2h10m` while
/// [`closed_for`](crate::data::accounts::closed_for) keeps it closed, then its newest reading as
/// a tile draws it. `no reading` for an account with none, and `reset since its reading` for one
/// whose every window has reset since. A file that cannot be read, or whose text is not a
/// reading, says so with the text.
fn account_lines(accounts: &[(&str, &str)], said: impl Fn(&str) -> crate::data::accounts::Said) -> Vec<String> {
    use crate::data::accounts::Said;
    let w = accounts.iter().map(|(n, _)| n.chars().count()).max().unwrap_or(0);
    let dw = accounts.iter().map(|(_, d)| d.chars().count()).max().unwrap_or(0);
    accounts
        .iter()
        .map(|&(n, d)| {
            let text = match said(n) {
                Said::Open(Some(open), closed) => {
                    let closed = closed.map(|s| format!("closed {}", fmt_dur(s)));
                    let parts = crate::board::allow_parts(&open, crate::board::Limits::All)
                        .into_iter()
                        .map(|(s, _)| s);
                    closed.into_iter().chain(parts).collect::<Vec<String>>().join(" · ")
                }
                s => s.words().unwrap_or_default(),
            };
            format!("{n:<w$}  {d:<dw$}  {text}")
        })
        .collect()
}
