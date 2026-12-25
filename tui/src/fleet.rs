//! The fleet's two headless forms and the widths a row is drawn at. The widths
//! stay because `--rows` consumers size columns from them.
use crate::branch::{FolderFault, folder_fault};
use crate::data::{Asker, Busy, Doubt, Pane, State, Verdict, fmt_dur};
use crate::theme::Theme;
use std::path::Path;

pub mod accounts_pick;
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
                th.glyph(p.state).0,
                p.id,
                p.wher,
                p.label(),
                if p.state == State::NeedsInput { &p.msg } else { &p.doing },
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
                "doing": p.doing, "said": p.said, "asked": p.asked, "msg": p.msg,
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

/// `cockpit-tui pane <name>` (#1408): the one pane whose own `@cockpit_role` is `<name>`, its
/// id alone on one line. Exit 1 and nothing on stdout when no pane holds the name or tmux is
/// not reachable; exit 3 when more than one does, each named on stderr and none printed, so a
/// script never takes the first; exit 2 for no name, an empty one, two, or one holding a
/// newline or a `\x1f`, which a pane's answer cannot carry whole.
pub fn pane_main(args: &[String]) -> i32 {
    let [name] = args else { return pane_usage() };
    if name.is_empty() || name.contains(['\n', '\u{1f}']) {
        return pane_usage();
    }
    let Some(ids) = crate::data::panes_named(name) else {
        crate::out::err_line("cockpit-tui: tmux is not reachable");
        return 1;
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
    crate::out::err_line("cockpit-tui: label needs one pane id like %3");
    2
}

/// `cockpit-tui label %N` (#1407): how a message names that pane, `session:window · name`,
/// cleaned for the terminal, alone on one line, for the shell's `label_ask`
/// (`scripts/lib/label.sh`): a pane the board's agent test counts by its session name, else its
/// folder's, as the plugin's format gives it, any other pane by its window name (#2116). Always
/// `·`, as the shell's own notes spell it. Nothing on stdout but the label: exit 1 when the pane
/// is gone or tmux is not reachable, 3 when tmux does not answer the read of the agent list,
/// which the agent test needs and which says nothing about the pane ([`crate::data::NoLabel`]),
/// and 2 for a missing or malformed id, or a second argument.
pub fn label_main(args: &[String]) -> i32 {
    let [pane] = args else { return label_usage() };
    if !crate::board::is_pane_id(pane) {
        return label_usage();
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
/// `accounts add %N` makes a new account's folder and opens a window that runs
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
/// `accounts auto` and `auto-all` only for what [`auto_logged`] and [`auto_all_logged`] say.
/// `accounts login` says each step it could not take and exits 1 then.
pub fn accounts_main(args: &[String]) -> i32 {
    let managed = crate::data::accounts::managed_root();
    let run = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => accounts_list(),
        ["dirs"] => accounts_dirs(),
        ["pick"] => return picker(&managed),
        ["start", name, pane] if crate::board::is_pane_id(pane) => accounts_start(name, pane, &managed),
        ["switch", pane, rest @ ..] if crate::board::is_pane_id(pane) && switch_flags(rest, false).is_some() => {
            let (seen, yes) = switch_flags(rest, false).unwrap_or_default();
            let extra: Vec<_> = seen.map(|a| crate::data::Seen::Pressed(a.to_string())).into_iter().collect();
            return switch_main(pane, &extra, yes, &managed);
        }
        ["auto", pane] if crate::board::is_pane_id(pane) => auto_logged(pane, false, &managed),
        ["auto", pane, "limit"] if crate::board::is_pane_id(pane) => auto_logged(pane, true, &managed),
        ["auto-all", name] => auto_all_logged(name, &managed),
        ["add", pane] if crate::board::is_pane_id(pane) => accounts_add(pane),
        ["login", dir] => return accounts_login(dir, None, &managed),
        ["login", dir, mark] => return accounts_login(dir, Some(*mark), &managed),
        ["token", name] => accounts_token::capture(name),
        ["kept", file] => return accounts_token::kept_main(file),
        ["claude"] => return claude_main(),
        _ => {
            crate::out::err_line(
                "cockpit-tui: accounts: usage: cockpit-tui accounts [pick | start <name> %N | switch %N [--seen <account>] [--yes[=text|=background]] | auto %N [limit] | auto-all <name> | add %N | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file> | claude]",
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
/// [`accounts_main`] says its error. `extra` is what the caller saw: `--seen`'s account, the one
/// the board showed when `m` was pressed (#2695). `yes` is what `--yes`, `--yes=text` or
/// `--yes=background` said yes to before a restart ([`Yes`](crate::data::Yes), #2673).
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
            stderr_note(&e.to_string());
            e.exit()
        }
    }
}

/// #2646: `cockpit-tui accounts claude`: [`claude_mark`] of `CLAUDE_PID` on stdout with exit 0,
/// or why not on stderr with exit 1, a line each. agent-state's `account-mod <pane> loaded` runs
/// it for the account mod, which hands it the `CLAUDE_PID` of the claude it runs in, so the
/// loaded mark names that claude whether or not its `SessionStart` hook has run yet.
fn claude_main() -> i32 {
    let pid = std::env::var("CLAUDE_PID").ok();
    match claude_mark(pid.as_deref(), &crate::data::agents::proc_root()) {
        Ok(mark) => {
            crate::out::line(mark);
            0
        }
        Err(why) => {
            crate::out::err_line(why);
            1
        }
    }
}

/// #2646: the claude process `pid` names, under the proc root `root`, as `<pid>:<start>`
/// ([`proc_mark`](crate::data::agents::proc_mark)), the shape of `@cockpit_claude_pid`. Err says
/// why not: no `pid`, or an empty one, or one that names no process whose start can be read.
fn claude_mark(pid: Option<&str>, root: &std::path::Path) -> Result<String, String> {
    let pid = pid.filter(|p| !p.is_empty()).ok_or("CLAUDE_PID is not set")?;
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
    let read = |n: &str| crate::data::accounts::reading(&root, n);
    let lines = account_lines(
        &shown.iter().map(|(n, d)| (*n, d.as_str())).collect::<Vec<_>>(),
        read,
        crate::data::sessions::now(),
    );
    Ok(lines)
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
/// the popup scripts/tm opens on prefix y runs it. Its exit and its action line are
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
    use crate::data::accounts;
    let found = accounts::read().and_then(|f| kept_root(&f.accounts).map(|root| (root, f)));
    let (root, found) = match found {
        Ok(f) => f,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: accounts: {e}"));
            return 2;
        }
    };
    if let Err(why) = crate::store::present_dir(&root.join(crate::data::accounts::DIR), crate::store::euid()) {
        crate::out::err_line(format_args!("cockpit-tui: accounts: {why}"));
        return 2;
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
    let ask = move || {
        let (tx, answers) = std::sync::mpsc::channel();
        for (i, set) in dirs.into_iter().enumerate() {
            let (tx, claude, none) = (tx.clone(), claude.clone(), none.clone());
            std::thread::spawn(move || {
                let said = set.and_then(|set| {
                    let status = accounts::auth_status(set.as_deref(), &claude, &none?);
                    accounts::auth_said(status, accounts::PICK_WAIT, || true)
                });
                let _ = tx.send((i, said));
            });
        }
        answers
    };
    let home = accounts::home();
    let rows = found
        .accounts
        .into_iter()
        .map(|(name, dir)| {
            let reading = accounts::reading(&root, &name);
            let email = home
                .clone()
                .and_then(|h| accounts::login(&accounts::account_config(std::path::Path::new(&h), &name, &dir)))
                .map(|l| l.map(|l| l.email));
            // #1817: a row has no room for why its config cannot be read, so the log has it
            if let Err(why) = &email {
                crate::data::log(&format!("accounts pick: {name}: email unknown: {why}"));
            }
            accounts_pick::Account {
                name,
                email,
                reading,
                login: None,
            }
        })
        .collect();
    accounts_pick::run(rows, || crate::pick::open_screen("accounts"), ask)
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
    let (win, cwd, at) = pane_at(pane)?;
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
/// below) or restarted as a new session with no resume.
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
/// tmux could not enter ([`folder_refused`]). [`launch`] restarts it, and the same tmux call then
/// unsets what the hooks wrote about the claude it ends ([`forget_claude`](crate::data::forget_claude), #1604), so the
/// tile shows no state and names no account until the new claude's hooks run.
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
/// #2838: after a turn that ended in an error, auto mode's restart also leaves a claude that may
/// still run a background command, read from /proc after the second read and right before the
/// restart ([`crate::data::bg_tree`], [`bg_left`]): no `Stop` counted them, as one does after a
/// turn that ended well. A command started between that read and respawn-pane is not seen. A
/// person's restart reads no tree.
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
    let (_, cwd, at) = pane_at(pane)?;
    let found = accounts::read()?;
    let listed = &found.accounts;
    let root = kept_root(listed)?;
    let (p, on, login) = crate::data::agent_at(pane, listed)
        .filter(|(p, _, _)| crate::data::agentid::is_claude(&p.cmd, true))
        .ok_or_else(|| format!("{pane} runs no claude, so there is nothing to switch"))?;
    // #1984: a subagent file the read could not read leaves whether one runs unknown, and so does
    // a `@cockpit_subs` that is not a count (#2029). Nothing in this process reads subagents
    // before `agent_at`, so the reason is that read's first.
    if let Some(why) = crate::data::subagents::take_unread() {
        return Err(
            format!("{pane} was not restarted, as the switch cannot tell whether its background subagents still run: {why}").into(),
        );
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
    let claude = crate::data::claude_id(&p);
    let read = Read::new(pane, found, root, on, login)?;
    let on = read.on.clone();
    let mut seen = vec![
        crate::data::Seen::Claude(claude),
        crate::data::Seen::Idle { by, free: doubt.is_none() },
        crate::data::Seen::Account(Some(on.clone())),
    ];
    seen.extend_from_slice(extra);
    let found = &read.found;
    let bill = ["@cockpit_bill", "@cockpit_bill_file", "@cockpit_bill_said"];
    // #2696: the pick, and for a restart each refusal and the login check, all before any write,
    // so the match below only writes. An account claude says is not logged in is passed over and
    // the next open one picked.
    let mut passed = Vec::new();
    // #2673: the @panestate a hand restart's draft gate holds it to, as the look below read it
    let mut state_seen = None;
    let (next, go) = loop {
        let (next, way) = read.pick(pane, &passed)?;
        let why = match way {
            Way::Mod => break (next, Go::Mod),
            Way::Clear => break (next, Go::Clear),
            Way::Restart(why) => why,
        };
        state_seen = hand_yes(pane, by, doubt, &[], "switch")?;
        let refused = |why: &str| format!("{pane} was not restarted under {next}: {why}");
        let (dir, set) = account_run(found, &next)?;
        accounts::api_key_helper(managed, dir).map_err(|why| refused(&why))?;
        let none = profiles_none().map_err(|why| refused(&why))?;
        let path = crate::data::pane_work(pane, &cwd, &at).map_err(refused)?.0.dir;
        if let Some(why) = folder_refused(&path) {
            return Err(refused(&why).into());
        }
        match logged_in(asked, &next, set, &none, checking) {
            Ok(true) => break (next, Go::Restart { why, dir, set, none, path }),
            Ok(false) => passed.push(next),
            Err(e) => return Err(refused(&format!("no word on whether {next} is logged in, as {e}")).into()),
        }
    };
    let also = passed_words(&passed);
    // #2696: the login check above can wait on claude, so the pane is read once more right before
    // the write, and a pane that started a turn, was restarted by another run or moved to another
    // account in the meantime is left as it is
    // #2695: the trust copy, for a restart onto an account other than main, comes before that
    // look, so nothing but the look stands between it and the write
    if let Go::Restart { dir, set: Some(_), .. } = &go {
        trust_said(&next, dir, note);
    }
    crate::data::unchanged(pane, crate::data::Act::Switch, &seen)?;
    match go {
        Go::Mod => {
            let file = accounts_token::path_for(&next)?;
            let file = file.to_str().ok_or_else(|| format!("{}: not UTF-8", file.display()))?;
            let to = next.as_str();
            // #2774: the bill is unset first and set last. One stall of the server cuts one copy
            // of one set, which twice_q's other copy makes good; two stalls can cut both copies of
            // a set. When both copies of the last set are lost, the unset first leaves the pane on
            // its login account, never the old account's name with the new account's file. The
            // order does not help when both copies of the file set are lost, the new name with the
            // old file: the read back below finds that, and any other loss.
            // #2673: the spent mark goes first, as the pane moves on
            let sets = [
                (crate::data::SPENT, None),
                (bill[0], None),
                (bill[1], Some(file)),
                (bill[2], None),
                (bill[0], Some(to)),
            ];
            crate::data::tmux_write_said(&crate::data::twice_q(pane, &sets))
                .map_err(|e| Unswitched::Write(e.map_refused(|_| format!("tmux did not bill {pane} to {next}"))))?;
            let on = format!("on {to}");
            bill_held(pane, to, Some((file, &["", on.as_str()][..])), &next, &format!("billed to {next}"))?;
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
            let sets: Vec<_> = [crate::data::SPENT].into_iter().chain(bill).map(|o| (o, None)).collect();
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
        Go::Restart { why, set, none, path, .. } => {
            let mut args = switch_args(pane, &next, &path, set, &crate::panel::request::claude_path(), &none)?;
            args.extend(crate::data::forget_claude(pane));
            // #2838: auto mode leaves a claude that may still run a background command, read from
            // /proc right before the restart, after a turn that ended in an error alone: after a
            // Stop its hooks' count of background shells holds it (Pane::busy). The claude must be
            // the one its @cockpit_claude_pid names. The account mod's ways restart nothing and read
            // none.
            // #2673: the pane is left on its closed account as for the draft gate, so its spent mark
            // names the claude its hooks named, when that is <pid>:<start> in digits, as the board
            // shows the mark for that claude alone
            if by == Asker::Auto && p.doubt() == Some(Doubt::Error) {
                let named = claude_named(pane);
                let tree = match &named {
                    Some(named) => crate::data::bg_tree(&p.pid, named),
                    None => crate::data::BgTree::CannotTell("tmux did not tell which claude its hooks named".into()),
                };
                if let Some(why) = bg_left(&tree) {
                    let claude = named.filter(|c| crate::data::agents::split_key(c).is_some());
                    return Err(Unswitched::Left(format!("{pane} was not restarted under {next}: {why}"), claude));
                }
            }
            gated_launch(pane, by, args, state_seen.as_deref(), &format!(" under {next}"), "switch")?;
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
/// command the rule doubts for `doubt`, unsent or queued text, and for `resume restart` what its
/// resume starts the claude without that changes its session, `dropped`, and one refusal names
/// each the yes does not cover ([`yes_line`]), `verb` naming the act. `Ok` with the @panestate
/// read beside the draft mark: when the person said yes to the background, [`gated_launch`]
/// restarts the pane only while it still reads that. `Ok(None)` when there was no read: auto mode
/// ([`Asker::Auto`]) asks no yes, and a yes to unsent or queued text needs no look at the mark.
pub(crate) fn hand_yes(pane: &str, by: Asker, doubt: Option<Doubt>, dropped: &[String], verb: &str) -> Result<Option<String>, String> {
    let Asker::Person { yes } = by else {
        return Ok(None);
    };
    let doubt = doubt.filter(|_| !yes.background);
    let dropped: &[String] = if yes.dropped { &[] } else { dropped };
    let look = if yes.text { None } else { Some(draft_read(pane)) };
    let unsent = look.as_ref().and_then(|r| restart_asks(r.as_deref()));
    if let Some(line) = yes_line(pane, yes, doubt, unsent.as_deref(), dropped, verb) {
        return Err(line);
    }
    Ok(look
        .flatten()
        .and_then(|r| draft_fields(Some(r.as_str())).map(|(_, _, s)| s.to_string())))
}

/// #2673: tmux runs the restart `args` of `pane` for `by`, auto mode's restart, and a hand one with
/// no yes to unsent or queued text, behind the draft gate
/// ([`when_no_draft`](crate::data::when_no_draft)).
/// `state_seen` is [`hand_yes`]'s @panestate, and `under` follows "restarted" and
/// `restart <pane>` in each refusal: ` under <account>` for the switch. `verb` names the act in
/// what to do once a turn that started is done: `switch` or `restart` ([`hand_left`]). `Err` when
/// tmux refused or did not answer the call, and when the gate left the pane, with why
/// ([`draft_left`], [`hand_left`]), and for auto mode the claude of its spent mark
/// ([`Unswitched::Left`], [`spent_claude`]).
pub(crate) fn gated_launch(
    pane: &str,
    by: Asker,
    mut args: Vec<String>,
    state_seen: Option<&str>,
    under: &str,
    verb: &str,
) -> Result<(), Unswitched> {
    let gate = !matches!(by, Asker::Person { yes } if yes.text);
    // auto mode, and a hand restart with no yes to the background, hold the restart to a
    // turn that is over; one a person said yes to the background for, to the @panestate its
    // look read, which a claude with no state or a cut turn holds too
    let refused = |why: String| format!("{pane} was not restarted{under}: {why}");
    let want = match by {
        Asker::Person { yes } if gate && yes.background => Some(state_seen.ok_or_else(|| refused(NO_DRAFT_WORD.to_string()))?),
        _ => None,
    };
    if gate {
        args = crate::data::when_no_draft(pane, &args, want).ok_or_else(|| {
            refused(format!(
                "its @panestate reads {:?}, which the draft gate cannot test",
                want.unwrap_or_default()
            ))
        })?;
    }
    // #2673: the gate's call is an if-shell, and what tmux may still make of it is the restart
    let said = launch(&args).map_err(|e| {
        let e = match e {
            crate::data::WriteError::Late(_) if gate => crate::data::WriteError::Late("respawn-pane".into()),
            e => e,
        };
        Unswitched::Write(e.map_refused(|_| format!("tmux did not restart {pane}{under}")))
    })?;
    if gate && said.trim_end() == crate::data::LEFT {
        let mark = draft_read(pane);
        return Err(match by {
            Asker::Auto => Unswitched::Left(refused(draft_left(mark.as_deref())), spent_claude(mark.as_deref())),
            Asker::Person { yes } => refused(hand_left(mark.as_deref(), want, yes, verb)).into(),
        });
    }
    Ok(())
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
            Err(format!("{pane} is not {is}: tmux holds bill {bill:?}, file {file:?}, said {was:?}; {help}").into())
        }
        Ok(None) => Err(format!("{pane} is gone, so whether it is {is} could not be read").into()),
        Err(why) => Err(Unswitched::Unsure(format!(
            "{pane} may be {is} or not: its bill could not be read back: {why}"
        ))),
    }
}

/// #2696: how [`accounts_switch`] moves a pane to the account it picked, each refusal made: [`Way`]
/// with what a restart runs under, the account's `dir`, the dir its claude runs under, `set`
/// ([`account_run`]), the empty folder `none` ([`profiles_none`]) and the pane's folder `path`.
enum Go<'a> {
    Mod,
    Clear,
    Restart {
        why: String,
        dir: &'a Path,
        set: Option<&'a str>,
        none: std::path::PathBuf,
        path: String,
    },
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
pub(crate) fn busy_line(pane: &str, busy: Busy, verb: &str) -> String {
    match busy {
        Busy::Running => format!("{pane} is running a turn: {verb} it once it is done"),
        Busy::Asking => format!("{pane} waits for an answer in its turn: {verb} it once it is done"),
        Busy::Subagents => format!("{pane} has background subagents still running: {verb} it once they are done"),
        Busy::NoState => format!("{pane} has no state from its hooks yet, so a turn may be running: {verb} it once it is done"),
        Busy::Job => format!("{pane} shows a background job's session, not a claude of its own, so there is nothing to {verb}"),
        Busy::BgHeld => format!("{pane} has background tasks that hold its turn: {verb} it once they are done"),
        Busy::BgBad(v) => format!(
            "send {pane} a prompt, which clears @cockpit_bg, then {verb} it once its turn is done: @cockpit_bg reads {v:?}, not a count of tasks"
        ),
    }
}

/// #2671: why a restart may cut off a background command of a claude [`Pane::busy`] doubts for
/// `doubt`, as the switch's refusal says it.
fn doubt_why(doubt: Doubt) -> String {
    let why = match doubt {
        Doubt::NoState => "has no state from its hooks, as before its first prompt or after Esc",
        Doubt::Error => "ended its turn in an error",
    };
    format!("it {why}, so a background command may still be running, and claude would lose track of it")
}

/// #2671, #2673: the refusal to restart `pane` by hand, for each thing the restart may lose that
/// the person's yes does not cover: unsent or queued text for `unsent`'s reason
/// ([`restart_asks`]), a background command [`Pane::busy`] doubts for `doubt` ([`doubt_why`]), and
/// what the resume starts the claude without that changes its session, `dropped`, all in one line.
/// It says why, then the flags of what `yes` covered and what it names ([`yes_flags`]), `verb`
/// naming the act: the board's question, asked again. `None` when none is there: nothing to ask.
fn yes_line(
    pane: &str,
    yes: crate::data::Yes,
    doubt: Option<Doubt>,
    unsent: Option<&str>,
    dropped: &[String],
    verb: &str,
) -> Option<String> {
    let (mut why, mut need) = (Vec::new(), yes);
    if let Some(u) = unsent {
        why.push(format!("{u}, and a restart loses any such text"));
        need.text = true;
    }
    if let Some(d) = doubt {
        why.push(doubt_why(d));
        need.background = true;
    }
    if !dropped.is_empty() {
        why.push(format!("a resume starts it without {}", dropped.join(", ")));
        need.dropped = true;
    }
    if why.is_empty() {
        return None;
    }
    let (why, flags) = (why.join(", and "), yes_flags(need, verb));
    Some(format!("{pane} was not restarted: {why}: pass {flags} to restart it anyway"))
}

/// #2671: `yes` as the flags that say it, for a refusal that names what to pass. `resume restart`
/// (`verb` `restart`) names each word, as its plain `--yes` would also say yes to what the
/// refusal did not name. The switch names `--yes` for text and background, its two words.
fn yes_flags(yes: crate::data::Yes, verb: &str) -> String {
    if verb != "restart" && yes.text && yes.background {
        return "--yes".to_string();
    }
    let words = [
        (yes.dropped, "--yes=dropped"),
        (yes.text, "--yes=text"),
        (yes.background, "--yes=background"),
    ];
    words.iter().filter(|(on, _)| *on).map(|(_, w)| *w).collect::<Vec<_>>().join(" ")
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
    mark: String,
    said: String,
}

impl Read {
    /// `pane`'s read, off `found` and `root`, with `on` and `login` as [`agent_at`](crate::data::agent_at)
    /// named them. Refused, with why: no account named for the pane (with the pool's note when the
    /// pool cannot be read, #2714), no pool or one that leaves the pane's account out, and no answer
    /// from tmux on the pane's process and marks.
    fn new(
        pane: &str,
        found: crate::data::accounts::Found,
        root: std::path::PathBuf,
        on: Option<String>,
        login: Option<String>,
    ) -> Result<Read, Unswitched> {
        use crate::data::accounts;
        let on = on.filter(|n| n != accounts::UNSEEN).ok_or_else(|| {
            found.with_pool_note(format!(
                "the board names no account for {pane}, so the switch cannot tell which one it leaves"
            ))
        })?;
        let raw = crate::data::global_option("@cockpit_pool")?;
        let pool = accounts::pool(&raw, &found.accounts).map_err(|e| found.with_pool_note(e))?;
        if !pool.contains(&on) {
            return Err(format!("{pane} runs on account {on}, which @cockpit_pool leaves out, so it stays there").into());
        }
        let marks = crate::data::tmux(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_pid}\u{1f}#{@cockpit_bill_mod}\u{1f}#{@cockpit_bill_said}",
        ])
        .ok_or_else(|| format!("tmux did not say whether {pane}'s claude has the account mod"))?;
        let (pid, mark, said) = marks
            .trim_end_matches('\n')
            .split_once('\u{1f}')
            .and_then(|(pid, rest)| Some((pid, rest.split_once('\u{1f}')?)))
            .map(|(pid, (mark, said))| (pid.to_string(), mark.to_string(), said.to_string()))
            .ok_or_else(|| format!("tmux did not say whether {pane}'s claude has the account mod"))?;
        let now = crate::data::sessions::now();
        Ok(Read {
            found,
            root,
            on,
            login,
            pool,
            now,
            pid,
            mark,
            said,
        })
    }

    /// #1817, #2696: the next open account of the pool after the pane's, passing over `passed`, and
    /// the way the switch goes to it: [`switch_way`] off the mod's mark, then [`token_kept`]. The
    /// one pick, for the switch's loop and the board's question ([`restarts`], #2671).
    fn pick(&self, pane: &str, passed: &[String]) -> Result<(String, Way), Unswitched> {
        use crate::data::accounts;
        let next = accounts::next_open(&self.pool, &self.on, passed, |n| {
            accounts::said(accounts::reading(&self.root, n), self.now, crate::data::Lines::NONE)
        })
        .map_err(|e| {
            if passed.is_empty() {
                e
            } else {
                format!("{e}; to log in, {}", log_in(passed))
            }
        })?;
        let live = || {
            crate::data::claude_proc(&self.pid)
                .ok_or_else(|| "claude process cannot be read, so the switch cannot tell whether it loaded the account mod".to_string())
        };
        let way = switch_way(&next, self.login.as_deref(), &self.mark, &self.said, live).map_err(|e| format!("{pane}'s {e}"))?;
        let way = token_kept(way, &next)?;
        Ok((next, way))
    }
}

/// #2671: whether the switch's first pick for `pane` restarts its claude, by the switch's own read
/// and pick ([`Read::pick`]), so the board's `m` asks exactly where the switch wants a yes. A
/// read or pick that fails is no restart: the switch then refuses with why, and a question would
/// ask about nothing. A restart onto a later account, after one claude says is not logged in, is a
/// restart too, so the first pick decides.
pub(crate) fn restarts(pane: &str) -> bool {
    let Ok(found) = crate::data::accounts::read() else { return false };
    let Ok(root) = kept_root(&found.accounts) else { return false };
    let Some((_, on, login)) = crate::data::agent_at(pane, &found.accounts) else {
        return false;
    };
    Read::new(pane, found, root, on, login)
        .and_then(|r| r.pick(pane, &[]))
        .is_ok_and(|(_, way)| matches!(way, Way::Restart(_)))
}

/// #2671: `accounts switch %N`'s flags after the pane, and `resume restart %N`'s:
/// `--seen <value>`, which its caller checks (an account for the switch, a claude for the restart),
/// then a plain `--yes` for all of
/// [`Yes`], or any of `--yes=text` and `--yes=background` (#2673), and with `dropped` (`resume
/// restart`'s) `--yes=dropped`, each at most once and in any order. `None` for any other words,
/// another `--yes=` value included, and `--yes=dropped` without `dropped`.
///
/// [`Yes`]: crate::data::Yes
pub(crate) fn switch_flags<'a>(rest: &[&'a str], dropped: bool) -> Option<(Option<&'a str>, crate::data::Yes)> {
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
        };
        return Some((seen, all));
    }
    let mut yes = Yes::default();
    for w in words {
        let said = match *w {
            "--yes=text" => &mut yes.text,
            "--yes=background" => &mut yes.background,
            "--yes=dropped" if dropped => &mut yes.dropped,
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

/// #2695: why [`accounts_switch`] moved nothing: its tmux write's error in `Write`, which may be
/// one tmux did not answer and may still make, or any other refusal in `Not`. `resume restart`
/// takes it from [`gated_launch`] (#2671).
pub(crate) enum Unswitched {
    Write(crate::data::WriteError),
    Not(String),
    /// #2774: the switch wrote the bill but could not read it back, so the pane may have moved, as
    /// for a write tmux did not answer: exit 4, and no caller words it as nothing moved.
    Unsure(String),
    /// #2673: auto mode's restart the draft gate left, or #2838's hold for a background command its
    /// claude may still run, why, and the claude of the spent mark, which [`auto_move`] writes: the
    /// draft gate's [`spent_claude`], or the claude the hold read from [`claude_named`].
    Left(String, Option<String>),
}

impl From<String> for Unswitched {
    fn from(why: String) -> Unswitched {
        Unswitched::Not(why)
    }
}

impl std::fmt::Display for Unswitched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unswitched::Write(e) => std::fmt::Display::fmt(e, f),
            Unswitched::Not(why) | Unswitched::Unsure(why) | Unswitched::Left(why, _) => f.write_str(why),
        }
    }
}

impl Unswitched {
    /// `accounts switch`'s exit for it: 4 for a write tmux did not answer and for a bill it could
    /// not read back, each of which may still have moved the pane, 1 for the rest.
    pub(crate) fn exit(&self) -> i32 {
        match self {
            Unswitched::Write(crate::data::WriteError::Late(_)) | Unswitched::Unsure(_) => 4,
            Unswitched::Write(crate::data::WriteError::Refused(_)) | Unswitched::Not(_) | Unswitched::Left(..) => 1,
        }
    }

    /// The line a caller says for it: [`WriteError::refused_as`](crate::data::WriteError::refused_as)
    /// for a write, its words as they are for [`Unswitched::Unsure`], which may have moved the
    /// pane, and `refused`'s words, given the reason, for the rest.
    fn refused_as(self, refused: impl FnOnce(String) -> String) -> String {
        match self {
            Unswitched::Write(e) => e.refused_as(refused),
            Unswitched::Unsure(why) => why,
            Unswitched::Not(why) | Unswitched::Left(why, _) => refused(why),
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
}

/// #1817: `way`, but a [`Way::Mod`] onto `next` restarts when the account mod would refuse
/// `next`'s token file at [`path_for`](accounts_token::path_for), by the one rule on its metadata
/// that the mod asks too ([`kept`](accounts_token::kept), #2334), as the mod would refuse the bill
/// at the pane's next prompt and that prompt would be lost. The switch never reads a token. Err when no config
/// folder names the path.
fn token_kept(way: Way, next: &str) -> Result<Way, String> {
    if way != Way::Mod {
        return Ok(way);
    }
    let file = accounts_token::path_for(next)?;
    let Err(why) = accounts_token::kept(&file) else {
        return Ok(Way::Mod);
    };
    let shown = crate::store::shown(&file);
    Ok(Way::Restart(format!("{next}'s setup-token file at {shown} is refused: {why}")))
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
/// claude now ([`claude_proc`](crate::data::claude_proc)), is that one. A claude that crashed fires no
/// SessionEnd, so its mark stays, and a new claude in the pane is another process: it restarts
/// ([`NOT_ITS`]). A bare `loaded`, written before the mark named its claude, is no mark. `live`
/// is read only for a loaded mark, and a read that fails is the switch's error: it cannot tell.
fn switch_way(
    next: &str,
    login: Option<&str>,
    mark: &str,
    said: &str,
    live: impl FnOnce() -> Result<String, String>,
) -> Result<Way, String> {
    if let Some(r) = said.strip_prefix("refused ") {
        let (bill, why) = r
            .split_once(' ')
            .filter(|(_, why)| !why.is_empty())
            .ok_or_else(|| format!("@cockpit_bill_said reads \"{said}\", a refusal that names no reason"))?;
        return Ok(Way::Restart(format!("the account mod refused {bill}'s token: {why}")));
    }
    if let Some(its) = crate::data::loaded_claude(mark) {
        return Ok(if live()? != its {
            Way::Restart(NOT_ITS.to_string())
        } else if login == Some(next) {
            Way::Clear
        } else {
            Way::Mod
        });
    }
    Ok(match mark {
        "held" => Way::Restart(GUARD.to_string()),
        _ => Way::Restart("its claude has not loaded the account mod".to_string()),
    })
}

/// #1604: [`accounts_auto`], its error also logged, as agent-state's `account-auto` runs it with
/// its output dropped: tmux's `run-shell` would show that in a pane. Exit 1 for an
/// `@cockpit_switch` it does not know or that tmux does not answer, and for accounts it cannot
/// read.
fn auto_logged(pane: &str, limit: bool, managed: &Path) -> Result<(), String> {
    accounts_auto(pane, limit, managed).inspect_err(|e| crate::data::log(&format!("accounts auto {pane}: {e}")))
}

/// #1604: [`accounts_auto_all`], its error also logged, as agent-state's `account-auto-all` runs
/// it with its output dropped. Exit 1 as for [`auto_logged`], and when the board cannot name the
/// account's panes ([`agents_on`](crate::data::agents_on)).
fn auto_all_logged(name: &str, managed: &Path) -> Result<(), String> {
    accounts_auto_all(name, managed).inspect_err(|e| crate::data::log(&format!("accounts auto-all {name}: {e}")))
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

/// #1604: auto mode at an account's closing edge. `acct-note` starts it, through agent-state's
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
/// its kept reading, as [`said`](crate::data::accounts::said) reads it for the switch's own pick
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
/// with -q. [`auto_move`]'s mark, when the draft gate or the background hold (#2838) left the pane,
/// goes behind an if-shell that the pane still holds the bill auto mode read when it decided
/// ([`spent_test`]), and its other branch unsets the mark: a person who moved the claude through the
/// account mod since has put it on an open account. Any other outcome unsets the mark with no test.
/// A write tmux refuses or does not answer is logged, one it did not answer in 2 s under the mark's
/// name as late, as it may still land ([`WriteError::named_as`](crate::data::WriteError::named_as),
/// #2695).
fn auto_pane(pane: &str, limit: bool, managed: &Path, asked: &mut Logins) -> Result<(), String> {
    let spent = crate::data::SPENT;
    let args: Vec<String> = match auto_move(pane, limit, managed, asked)? {
        None => crate::data::twice_q(pane, &[(spent, None)]).into_iter().map(String::from).collect(),
        Some((mark, bill)) => {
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

/// #1604: [`auto_pane`]'s move, and for a restart the draft gate or the background hold (#2838)
/// left the spent mark it leaves (#2673), `<end> <pid>:<start>`, the end of the closed window as a
/// unix second and the claude the draft mark was read for ([`spent_claude`]) or the hold read, with
/// the bill auto mode read beside the account. `None` for any other outcome.
fn auto_move(pane: &str, limit: bool, managed: &Path, asked: &mut Logins) -> Result<Option<(String, String)>, String> {
    use crate::data::{Lines, accounts, accounts::Said, log};
    let Some((on, bill)) = crate::data::account_bill_at(pane).filter(|(n, _)| n != accounts::UNSEEN) else {
        return Ok(None);
    };
    let root = kept_root(&accounts::read()?.accounts)?;
    let now = crate::data::sessions::now();
    let said = accounts::said(accounts::reading(&root, &on), now, Lines::NONE);
    let left = match (said.closed(), said) {
        (Some(left), _) => left,
        (None, s @ (Said::Unreadable(_) | Said::NotReading(_))) => {
            let why = s.words().unwrap_or_default();
            log(&format!(
                "accounts auto {pane}: account {on}: {why}, so it cannot tell whether {on} is closed, and it stays"
            ));
            return Ok(None);
        }
        (None, s) => {
            if limit {
                let what = s.words().unwrap_or_else(|| "a window open".into());
                log(&format!(
                    "accounts auto {pane}: the turn failed on rate_limit, but the kept reading does not close {on} ({what}), so it stays"
                ));
            }
            return Ok(None);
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
            None
        }
        Err(Unswitched::Left(why, claude)) => {
            stays(Unswitched::Not(why));
            claude.map(|claude| (format!("{} {claude}", now + left), bill))
        }
        Err(why) => {
            stays(why);
            None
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
        format!("pass {} to restart it anyway", yes_flags(need, verb))
    };
    format!("{why}: {then}")
}

/// #2673: why the draft gate left a pane whose claude started a turn after the switch read it.
const TURN_STARTED: &str = "its turn started when tmux was to restart it";

/// #2838: why auto mode's restart leaves a pane whose claude may still run a background command
/// ([`crate::data::bg_tree`]), with the rule, or `None` when none runs. A command in a session of
/// its own outlives respawn-pane, so the words say claude would lose track of it, not that it
/// stops.
fn bg_left(tree: &crate::data::BgTree) -> Option<String> {
    use crate::data::BgTree;
    let why = match tree {
        BgTree::None => return None,
        BgTree::Running(n) => {
            format!("a background command it started is still running ({n}), and a restart would lose track of it")
        }
        BgTree::CannotTell(why) => format!("cannot tell whether a background command it started still runs: {why}"),
    };
    Some(format!(
        "{why}; auto mode restarts no pane whose claude may still run a background command, and m restarts it by hand"
    ))
}

/// #2673: why auto mode's restart left a pane ([`draft_why`]), with the rule.
fn draft_left(read: Option<&str>) -> String {
    format!(
        "{}; auto mode restarts no pane that may hold unsent or queued text, and m restarts it by hand",
        draft_why(read, None)
    )
}

/// #2673: the claude for the spent mark of a pane auto mode's draft gate left, from `read`
/// ([`draft_read`]) as tmux gave it after the restart's call: its `@cockpit_claude_pid`, when its
/// draft mark does not read `0` for it, as it may hold unsent or queued text. `None` for a mark
/// that reads `0` for its claude (a turn started, or the mark changed back), for a read tmux did
/// not answer, and for a `@cockpit_claude_pid` that is not `<pid>:<start>` in digits
/// ([`split_key`](crate::data::agents::split_key)), as the board shows a mark only for the claude
/// it names.
fn spent_claude(read: Option<&str>) -> Option<String> {
    let (mark, claude, _) = draft_fields(read)?;
    (crate::data::draft_of(mark, claude) != crate::data::Draft::Empty && crate::data::agents::split_key(claude).is_some())
        .then(|| claude.to_string())
}

/// #2673: `pane`'s draft mark ([`DRAFT`](crate::data::DRAFT)), its `@cockpit_claude_pid` and its
/// `@panestate`, joined by `\x1f` in one read, as [`draft_why`] and [`restart_asks`] take them.
fn draft_read(pane: &str) -> Option<String> {
    let read = format!("#{{{}}}\u{1f}#{{@cockpit_claude_pid}}\u{1f}#{{@panestate}}", crate::data::DRAFT);
    crate::data::tmux(&["display-message", "-p", "-t", pane, read.as_str()])
}

/// #2838: the claude `pane`'s `@cockpit_claude_pid` names, from one [`draft_read`], or `None` when
/// tmux gave no answer, which auto mode's hold reads as cannot tell.
fn claude_named(pane: &str) -> Option<String> {
    draft_fields(draft_read(pane).as_deref()).map(|(_, claude, _)| claude.to_string())
}

/// #2673: the three fields of `read` ([`draft_read`]), or `None` for no answer or fewer fields.
fn draft_fields(read: Option<&str>) -> Option<(&str, &str, &str)> {
    let mut f = read?.trim_end_matches('\n').split('\u{1f}');
    Some((f.next()?, f.next()?, f.next()?))
}

/// #2673: what the switch says when tmux gave no draft mark to read.
const NO_DRAFT_WORD: &str = "tmux did not say whether it holds unsent or queued text";

/// #2673: why a restart could lose unsent or queued text in a pane whose draft mark is `mark` and
/// whose claude is `claude`, as [`draft_of`](crate::data::draft_of) reads them. None for a `0` of
/// its claude. A `1` is unsent or queued text. None is a claude without the account mod's draft
/// mark, where nobody can tell (the owner ruled on 2026-12-24 that auto mode leaves such a pane,
/// and `m` asks). A `0` of another claude is a mark its claude outlived.
fn unsent_why(mark: &str, claude: &str) -> Option<String> {
    use crate::data::Draft;
    let nobody = "so nobody can tell whether it holds unsent or queued text";
    Some(match crate::data::draft_of(mark, claude) {
        Draft::Empty => return None,
        Draft::Typed => "it holds unsent or queued text".to_string(),
        Draft::Other => format!("its draft mark is from another claude than the one it runs, {nobody}"),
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
/// [`crate::data::pane_work`] takes for a pane that is no agent's (#2467), or that it is not there.
/// A window field that is no window id ([`crate::board::is_window_id`]) is refused with what it held
/// (#2537). `@cockpit_dir` comes last: a value set by hand may hold anything.
fn pane_at(pane: &str) -> Result<(String, String, String), String> {
    let fmt = "#{window_id}\u{1f}#{pane_current_path}\u{1f}#{@cockpit_dir}";
    let at = crate::data::tmux(&["display-message", "-p", "-t", pane, fmt]).unwrap_or_default();
    let (w, rest) = at
        .trim_end_matches('\n')
        .split_once('\u{1f}')
        .filter(|(w, _)| !w.is_empty())
        .ok_or_else(|| format!("{pane} is not there"))?;
    if !crate::board::is_window_id(w) {
        return Err(format!("tmux named no window for {pane}: {w:?}"));
    }
    let (c, d) = rest.split_once('\u{1f}').unwrap_or((rest, ""));
    Ok((w.to_string(), c.to_string(), d.to_string()))
}

/// #1815: a new account. The next `~/.claude-<N>` is made
/// ([`next_folder`](crate::data::accounts::next_folder)), and a window after `pane`'s that logs
/// claude in under it ([`add_args`]), then runs the board's command, which the plugin keeps in
/// `@cockpit_tui_cmd`, with the folder's mark
/// ([`made_mark`](crate::data::accounts::made_mark)) as it was made. When tmux refuses the window
/// the folder, still empty, goes again. When tmux does not answer, the window may still open and
/// log in under the folder, so it stays and the error names it (#2695).
fn accounts_add(pane: &str) -> Result<(), String> {
    let home = crate::data::accounts::home()?;
    let (win, _, _) = pane_at(pane)?;
    let cmd = crate::data::global_option("@cockpit_tui_cmd")?;
    if cmd.is_empty() {
        return Err("@cockpit_tui_cmd is not set, which the plugin sets as it loads".into());
    }
    let (n, dir) = crate::data::accounts::next_folder(&home)?;
    let opened = dir
        .to_str()
        .ok_or_else(|| format!("{}: not UTF-8", dir.display()))
        .and_then(|d| {
            let mark = crate::data::accounts::made_mark(&dir)?;
            add_args(&win, &home, n, d, &mark, &crate::panel::request::claude_path(), &cmd)
        })
        .map_err(crate::data::WriteError::Refused)
        .and_then(|args| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::data::tmux_write_said(&args).map_err(|e| e.map_refused(|said| format!("tmux opened no window to log in: {said}")))
        });
    match opened {
        Ok(_) => Ok(()),
        Err(e @ crate::data::WriteError::Late(_)) => Err(format!(
            "{e}. {} is kept for its login. If no Add account window opens, it is empty and safe to remove",
            crate::store::shown(&dir)
        )),
        Err(e) => {
            let _ = std::fs::remove_dir(&dir); // made empty above; the error says what failed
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
pub fn add_args(win: &str, home: &str, n: u32, dir: &str, mark: &str, claude: &str, board: &str) -> Result<Vec<String>, String> {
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
/// account's steps end with the setup-token offer ([`setup_token`]). SIGINT is back at
/// its default for that wait, so Ctrl-C closes the window too. After a SIGHUP, the window closed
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
    let failed = added_steps(dir, mark, managed);
    // SAFETY: SIG_DFL, no handler. Ctrl-C at the prompt closes the window, as the login is over.
    unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
    crate::out::line("Enter closes this window");
    let _ = std::io::stdin().read_line(&mut String::new()); // any answer, or none, closes it
    i32::from(failed)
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
/// ([`made_number`](crate::data::accounts::made_number)). Whether the login finished is claude's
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
/// ([`trust_from_main`]), with each line that says what that did.
fn added_steps(dir: &str, mark: Option<&str>, managed: &Path) -> bool {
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
    let Some(n) = accounts::made_number(&home, dir) else {
        say(&format!("{shown} is no folder accounts add makes, so it is left as it is"));
        return true;
    };
    let d = std::path::Path::new(dir);
    // #2541: a state folder, and in it the empty folder the check reads profiles from, or the
    // reason there is none, which is the check's no answer
    let status = profiles_none()
        .and_then(|none| accounts::api_key_helper(managed, d).map(|()| none))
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
    let name = n.to_string();
    let mut failed = false;
    let home = std::path::Path::new(&home);
    let mut who = None;
    match accounts::login(&accounts::account_config(home, &name, d)) {
        Ok(Some(l)) => {
            let email = crate::pick::clean(&l.email);
            crate::out::line(format_args!("account {n} is logged in as {email}, its folder {shown}"));
            who = Some(email.clone());
            match same_login(home, &name, &l) {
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
            "account {n} is logged in with no account email (an API key or token login), its folder {shown}"
        )),
        Err(why) => {
            say(&format!(
                "account {n} is logged in, but its config could not be read: {why}, its folder {shown}"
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
    let trust = trust_from_main(&name, d);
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
    setup_token(&name, dir, who.as_deref());
    failed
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
/// a byte of the paste, and the token goes to its file alone. The offer's answer is read as the
/// paste is, with echo off ([`secret_line`](crate::backend::secret_line)), so nothing typed there
/// is drawn, and to the end of its line, so no tail of it is left for the Enter read. Ctrl-C there,
/// or during the steps before it, ends it with no setup-token run, and a read that fails is said.
/// A hangup mid-line is no answer: the read gives its Err, said as `could not be read: the terminal
/// closed before Enter`. A `y` that Enter ended counts only while the window is there ([`HUNG_UP`]),
/// for a hangup that lands between that read and this check, where the `y` path would print its
/// sign-in line and clear a closing window. [`claude_child`] kills a setup-token started after a
/// hangup, and a paste read as the window closed writes nothing.
fn setup_token(name: &str, dir: &str, email: Option<&str>) {
    use std::sync::atomic::Ordering::SeqCst;
    let later = || {
        crate::out::line(format_args!(
            "no setup-token kept; run cockpit-tui accounts token {name} later to keep one"
        ))
    };
    crate::out::print(format_args!(
        "Keep a setup-token for account {name}, for a switch through the account mod? y to start, Enter to skip: "
    ));
    // A Ctrl-C during the steps before it, the hooks or the trust copy, stops the offer too.
    let answer = if CTRL_C_AFTER_LOGIN.load(SeqCst) {
        Err(crate::backend::INTERRUPTED.to_string())
    } else {
        crate::backend::secret_line(libc::STDIN_FILENO, OFFER_CAP)
    };
    // Enter was not echoed, so this ends the prompt's line.
    crate::out::line("");
    match answer {
        Err(why) if why == crate::backend::INTERRUPTED => {
            crate::out::line("the setup-token offer was stopped by Ctrl-C");
            later();
            return;
        }
        Err(why) => {
            crate::out::line(format_args!("the setup-token offer could not be read: {why}"));
            later();
            return;
        }
        Ok(a) if String::from_utf8_lossy(&a).trim() == "y" && !HUNG_UP.load(SeqCst) => {}
        Ok(_) => {
            later();
            return;
        }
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

/// #1817: the cap the setup-token offer gives [`secret_line`](crate::backend::secret_line), which
/// keeps cap + 1 bytes of a longer line and reads the rest of it and drops it, so none is left for
/// the window's Enter read.
const OFFER_CAP: usize = 64;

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

/// #1817: the window's screen, then its tmux history, cleared, so the token `claude setup-token`
/// drew stays in neither: `send-keys -R`, which tmux(1) gives as "-R causes the terminal state to
/// be reset", and which clears the pane's screen, then `clear-history`, in one tmux call, so tmux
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
/// board can tell that no claude runs on it ([`agents_on`](crate::data::agents_on)). While one runs
/// there, or when the board cannot tell, it copies none and says why. The one rule for Add account,
/// `accounts start` and `accounts switch` (#1725).
fn trust_from_main(name: &str, dir: &std::path::Path) -> Trust {
    use crate::data::accounts;
    let not = |why: String| Trust {
        seen: None,
        copy: Err(why),
    };
    match crate::data::agents_on(name) {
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

/// #1815: the plugin's `install.sh --hooks` for the account at `dir`, CLAUDE_CONFIG_DIR set to it,
/// found by the plugin's folder that cockpit.tmux puts in TMUX_COCKPIT_DIR. Its lines go to the
/// window, and it reads no answer.
fn install_hooks(dir: &std::path::Path) -> Result<(), String> {
    let plugin = std::env::var_os("TMUX_COCKPIT_DIR").filter(|v| !v.is_empty()).ok_or(
        "TMUX_COCKPIT_DIR is not set, so the hooks were not installed: run install.sh --hooks with CLAUDE_CONFIG_DIR set to the folder",
    )?;
    let script = std::path::Path::new(&plugin).join("install.sh");
    let shown = crate::store::shown(&script);
    let st = std::process::Command::new(&script)
        .arg("--hooks")
        .env("CLAUDE_CONFIG_DIR", dir)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("cannot run {shown}: {e}"))?;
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
    let why = format!("cockpit: claude for {name} did not start: {path} is gone or can't be entered");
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
pub fn account_lines(accounts: &[(&str, &str)], reading: impl Fn(&str) -> crate::data::accounts::Kept, now: u64) -> Vec<String> {
    use crate::data::{Lines, accounts::Said, accounts::said};
    let w = accounts.iter().map(|(n, _)| n.chars().count()).max().unwrap_or(0);
    let dw = accounts.iter().map(|(_, d)| d.chars().count()).max().unwrap_or(0);
    accounts
        .iter()
        .map(|&(n, d)| {
            let text = match said(reading(n), now, Lines::NONE) {
                Said::Open(Some(open), closed) => {
                    let closed = closed.map(|s| format!("closed {}", fmt_dur(s)));
                    let parts = crate::board::allow_parts(&open).into_iter().map(|(s, _)| s);
                    closed.into_iter().chain(parts).collect::<Vec<String>>().join(" · ")
                }
                s => s.words().unwrap_or_default(),
            };
            format!("{n:<w$}  {d:<dw$}  {text}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Way, account_lines, add_args, busy_line, claude_mark, draft_in, draft_left, end_of, hand_left, restart_asks, spent_claude,
        start_args, switch_args, switch_flags, switch_way, yes_line,
    };
    use crate::data::accounts::STRIPPED;
    use crate::data::{Busy, Doubt, State, Yes};
    use std::path::Path;

    const T: u64 = 1_793_700_000;

    /// #2673: each draft mark auto mode's restart left a pane for says its own reason, and each
    /// ends with the rule and the way by hand.
    #[test]
    fn a_left_restart_says_why_by_the_draft_mark() {
        let tail = "; auto mode restarts no pane that may hold unsent or queued text, and m restarts it by hand";
        let nobody = "nobody can tell whether it holds unsent or queued text";
        for (read, why) in [
            (Some("1 4:5\u{1f}4:5\u{1f}done\n"), "it holds unsent or queued text".to_string()),
            (
                Some("\u{1f}4:5\u{1f}done\n"),
                format!("its claude has no draft mark from the account mod, so {nobody}"),
            ),
            (
                Some("0 4:5\u{1f}4:5\u{1f}done\n"),
                "its draft mark did not read 0 for its claude when tmux was to restart it".into(),
            ),
            (
                Some("0 4:5\u{1f}4:5\u{1f}running\n"),
                "its turn started when tmux was to restart it".into(),
            ),
            (
                Some("0 4:6\u{1f}4:5\u{1f}done\n"),
                format!("its draft mark is from another claude than the one it runs, so {nobody}"),
            ),
            (
                Some("0 \u{1f}\u{1f}done\n"),
                format!("its draft mark is from another claude than the one it runs, so {nobody}"),
            ),
            (
                Some("x\u{1f}4:5\u{1f}done\n"),
                "its draft mark reads \"x\", not 0 or 1 and a claude".into(),
            ),
            (Some("1 4:5\n"), "tmux did not say whether it holds unsent or queued text".into()),
            (None, "tmux did not say whether it holds unsent or queued text".into()),
        ] {
            assert_eq!(draft_left(read), format!("{why}{tail}"), "{read:?}");
        }
    }

    /// #2673: the hand switch asks before a restart for every draft mark but a `0` of the pane's
    /// claude, in the words the gate gives, and when tmux gave no mark to read, and its refusal
    /// says how to restart anyway.
    #[test]
    fn a_hand_restart_asks_unless_the_mark_reads_0_for_its_claude() {
        assert_eq!(restart_asks(Some("0 4:5\u{1f}4:5\u{1f}done\n")), None);
        let nobody = "nobody can tell whether it holds unsent or queued text";
        for (read, why) in [
            (Some("1 4:5\u{1f}4:5\u{1f}done\n"), "it holds unsent or queued text".to_string()),
            (
                Some("\u{1f}4:5\u{1f}done\n"),
                format!("its claude has no draft mark from the account mod, so {nobody}"),
            ),
            (
                Some("0 4:6\u{1f}4:5\u{1f}done\n"),
                format!("its draft mark is from another claude than the one it runs, so {nobody}"),
            ),
            (
                Some("x\u{1f}4:5\u{1f}done\n"),
                "its draft mark reads \"x\", not 0 or 1 and a claude".into(),
            ),
            (Some("0 4:5\n"), "tmux did not say whether it holds unsent or queued text".into()),
            (None, "tmux did not say whether it holds unsent or queued text".into()),
        ] {
            assert_eq!(restart_asks(read), Some(why), "{read:?}");
        }
    }

    /// #2671, #2673: the hand switch's refusal names each thing the yes does not cover, and the flag
    /// that covers what it names: unsent or queued text alone `--yes=text`, a background command
    /// alone `--yes=background`, both `--yes`, and the one a yes did not name `--yes`, as its own flag
    /// would drop what the yes named. With neither there is nothing to ask. `resume restart`'s
    /// refusal joins what its resume drops, and names each word, those the yes gave too.
    #[test]
    fn a_refusal_names_what_the_yes_does_not_cover() {
        let typed = "it holds unsent or queued text";
        let bg = "so a background command may still be running, and claude would lose track of it";
        assert_eq!(
            yes_line("%5", Yes::default(), None, Some(typed), &[], "switch").as_deref(),
            Some(
                "%5 was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=text to restart it anyway"
            )
        );
        assert_eq!(
            yes_line("%5", Yes::default(), Some(Doubt::Error), Some(typed), &[], "switch"),
            Some(format!(
                "%5 was not restarted: {typed}, and a restart loses any such text, and it ended its turn in an error, {bg}: pass --yes to restart it anyway"
            ))
        );
        let background = Yes {
            text: false,
            background: true,
            dropped: false,
        };
        assert_eq!(
            yes_line("%5", background, None, Some(typed), &[], "switch"),
            Some(format!(
                "%5 was not restarted: {typed}, and a restart loses any such text: pass --yes to restart it anyway"
            ))
        );
        let text = Yes {
            text: true,
            background: false,
            dropped: false,
        };
        assert_eq!(
            yes_line("%5", text, Some(Doubt::Error), None, &[], "switch"),
            Some(format!(
                "%5 was not restarted: it ended its turn in an error, {bg}: pass --yes to restart it anyway"
            ))
        );
        assert_eq!(yes_line("%5", Yes::default(), None, None, &[], "switch"), None);
        // resume restart names each word it needs and each the yes gave, never a plain --yes
        let dropped = Yes {
            text: false,
            background: false,
            dropped: true,
        };
        let key = ["the env ANTHROPIC_API_KEY".to_string()];
        assert_eq!(
            yes_line("%5", Yes::default(), Some(Doubt::Error), Some(typed), &key, "restart"),
            Some(format!(
                "%5 was not restarted: {typed}, and a restart loses any such text, and it ended its turn in an error, {bg}, and a resume starts it without the env ANTHROPIC_API_KEY: pass --yes=dropped --yes=text --yes=background to restart it anyway"
            ))
        );
        assert_eq!(
            yes_line("%5", dropped, None, Some(typed), &[], "restart"),
            Some(format!(
                "%5 was not restarted: {typed}, and a restart loses any such text: pass --yes=dropped --yes=text to restart it anyway"
            ))
        );
        assert_eq!(
            yes_line("%5", text, None, None, &["--verbose".to_string()], "restart"),
            Some(
                "%5 was not restarted: a resume starts it without --verbose: pass --yes=dropped --yes=text to restart it anyway"
                    .to_string()
            )
        );
    }

    /// #2673: the gate's refusal of a hand restart says to pass `--yes=text`, or `--yes` after a
    /// yes to the background, but for a turn that started, which no yes moves: switch it once it
    /// is done, or for `resume restart` restart it once it is done (#2671). `resume restart`
    /// names each word.
    #[test]
    fn a_hand_restart_the_gate_left_says_what_to_do() {
        let background = Yes {
            text: false,
            background: true,
            dropped: false,
        };
        assert_eq!(
            hand_left(Some("1 4:5\u{1f}4:5\u{1f}done\n"), None, Yes::default(), "switch"),
            "it holds unsent or queued text: pass --yes=text to restart it anyway"
        );
        // a turn started: @panestate moved off what the switch read, an unset one here
        assert_eq!(
            hand_left(Some("0 4:5\u{1f}4:5\u{1f}running\n"), Some(""), background, "switch"),
            "its turn started when tmux was to restart it: switch it once it is done"
        );
        assert_eq!(
            hand_left(Some("0 4:5\u{1f}4:5\u{1f}running\n"), Some(""), background, "restart"),
            "its turn started when tmux was to restart it: restart it once it is done"
        );
        // a cut turn's running, as the switch read it: the mark is what changed
        assert_eq!(
            hand_left(Some("0 4:5\u{1f}4:5\u{1f}running\n"), Some("running"), background, "switch"),
            "its draft mark did not read 0 for its claude when tmux was to restart it: pass --yes to restart it anyway"
        );
        // resume restart names each word: the yes it gave, and text
        let dropped = Yes {
            text: false,
            background: false,
            dropped: true,
        };
        assert_eq!(
            hand_left(Some("1 4:5\u{1f}4:5\u{1f}done\n"), None, dropped, "restart"),
            "it holds unsent or queued text: pass --yes=dropped --yes=text to restart it anyway"
        );
        assert_eq!(
            hand_left(Some("0 4:5\u{1f}4:5\u{1f}running\n"), Some("running"), background, "restart"),
            "its draft mark did not read 0 for its claude when tmux was to restart it: pass --yes=text --yes=background to restart it anyway"
        );
    }

    /// #2673: the spent mark names the pane's claude when its draft mark does not read `0` for it,
    /// and only a claude as `<pid>:<start>` in digits. A `0` of its claude, a read tmux did not
    /// answer or one with fewer fields names none.
    #[test]
    fn the_spent_mark_names_a_claude_in_digits_alone() {
        for read in ["1 4:5\u{1f}4:5\u{1f}done\n", "\u{1f}4:5\u{1f}done\n", "0 4:6\u{1f}4:5\u{1f}done\n"] {
            assert_eq!(spent_claude(Some(read)).as_deref(), Some("4:5"), "{read:?}");
        }
        for read in [
            Some("0 4:5\u{1f}4:5\u{1f}done\n"),
            Some("1 4:5x\u{1f}4:5x\u{1f}done\n"),
            Some("1 a;b\u{1f}a;b\u{1f}done\n"),
            Some("1 \u{1f}\u{1f}done\n"),
            Some("1 4:5\n"),
            None,
        ] {
            assert_eq!(spent_claude(read), None, "{read:?}");
        }
    }

    /// #2673: the board's read of the draft mark: a read tmux did not answer, or one with fewer
    /// fields, is unknown, so `m` asks; a whole read is the mark as `draft_of` reads it.
    #[test]
    fn a_draft_read_tmux_did_not_answer_is_unknown() {
        use crate::data::Draft;
        assert_eq!(draft_in(None), Draft::Unknown);
        assert_eq!(draft_in(Some("0 4:5\n")), Draft::Unknown);
        assert_eq!(draft_in(Some("0 4:5\u{1f}4:5\u{1f}done\n")), Draft::Empty);
        assert_eq!(draft_in(Some("1 4:5\u{1f}4:5\u{1f}done\n")), Draft::Typed);
    }

    /// The live read of the pane's claude, for a mark that is no loaded one: never made.
    fn unread() -> Result<String, String> {
        panic!("the pane's claude was read for a mark that names none")
    }

    /// The pane's claude now, as [`crate::data::claude_proc`] names it.
    fn live() -> Result<String, String> {
        Ok("4242:987654".into())
    }

    /// #2671: every reason [`Pane::busy`](crate::data::Pane::busy) gives has its own refusal at
    /// the switch's first read ([`busy_line`]) and its own words at the second read
    /// ([`Busy::now`](crate::data::Busy::now)), one row each.
    #[test]
    fn every_busy_reason_has_its_own_words_at_both_reads() {
        let wait = "switch it once it is done";
        let rows: [(Busy, State, String, &str); 7] = [
            (Busy::Running, State::Running, format!("%5 is running a turn: {wait}"), "running"),
            (Busy::Asking, State::NeedsInput, format!("%5 waits for an answer in its turn: {wait}"), "needs-input"),
            (
                Busy::Subagents,
                State::Done,
                "%5 has background subagents still running: switch it once they are done".into(),
                "background subagents running",
            ),
            (
                Busy::NoState,
                State::Unknown,
                format!("%5 has no state from its hooks yet, so a turn may be running: {wait}"),
                "no state from its hooks",
            ),
            (
                Busy::Job,
                State::Unknown,
                "%5 shows a background job's session, not a claude of its own, so there is nothing to switch".into(),
                "a background job's session",
            ),
            (
                Busy::BgHeld,
                State::Unknown,
                "%5 has background tasks that hold its turn: switch it once they are done".into(),
                "background tasks that hold its turn",
            ),
            (
                Busy::BgBad("x".into()),
                State::Unknown,
                "send %5 a prompt, which clears @cockpit_bg, then switch it once its turn is done: @cockpit_bg reads \"x\", not a count of tasks".into(),
                "@cockpit_bg reads \"x\"",
            ),
        ];
        for (busy, state, first, second) in rows {
            assert_eq!(busy_line("%5", busy.clone(), "switch"), first, "{busy:?} at the first read");
            assert_eq!(busy.now(state), second, "{busy:?} at the second read");
        }
    }

    /// #2671: each doubt of [`Pane::busy`](crate::data::Pane::busy) has its own refusal of a
    /// restart without a yes to the background, which says why and how to restart anyway.
    #[test]
    fn every_doubt_has_its_own_refusal_of_a_restart_without_yes() {
        let tail =
            "so a background command may still be running, and claude would lose track of it: pass --yes=background to restart it anyway";
        let rows = [
            (
                Doubt::NoState,
                "has no state from its hooks, as before its first prompt or after Esc",
            ),
            (Doubt::Error, "ended its turn in an error"),
        ];
        for (doubt, why) in rows {
            assert_eq!(
                yes_line("%5", Yes::default(), Some(doubt), None, &[], "switch"),
                Some(format!("%5 was not restarted: it {why}, {tail}")),
                "{doubt:?}"
            );
        }
    }

    /// #2671: `accounts switch %N` takes `--seen <account>`, then a plain `--yes`, which says yes
    /// to all, or `--yes=text` and `--yes=background` (#2673), each at most once and in any order,
    /// and no other words: another `--yes=` value is a usage error, never a yes, and so is
    /// `--yes=dropped`, `resume restart`'s alone, which it takes with `dropped`.
    #[test]
    fn the_switch_takes_seen_then_yes() {
        let (none, all) = (
            Yes::default(),
            Yes {
                text: true,
                background: true,
                dropped: true,
            },
        );
        let both = Yes {
            text: true,
            background: true,
            dropped: false,
        };
        let dropped = Yes {
            text: true,
            background: false,
            dropped: true,
        };
        let text = Yes {
            text: true,
            background: false,
            dropped: false,
        };
        let bg = Yes {
            text: false,
            background: true,
            dropped: false,
        };
        assert_eq!(switch_flags(&[], false), Some((None, none)));
        assert_eq!(switch_flags(&["--yes"], false), Some((None, all)));
        assert_eq!(switch_flags(&["--yes=text"], false), Some((None, text)));
        assert_eq!(switch_flags(&["--yes=background"], false), Some((None, bg)));
        assert_eq!(switch_flags(&["--yes=background", "--yes=text"], false), Some((None, both)));
        assert_eq!(switch_flags(&["--seen", "2"], false), Some((Some("2"), none)));
        assert_eq!(switch_flags(&["--seen", "2", "--yes"], false), Some((Some("2"), all)));
        assert_eq!(switch_flags(&["--seen", "2", "--yes=text"], false), Some((Some("2"), text)));
        assert_eq!(switch_flags(&["--yes=text", "--yes=dropped"], true), Some((None, dropped)));
        let bad: [&[&str]; 10] = [
            &["--yes", "--seen", "2"],
            &["--yes", "--yes"],
            &["--yes", "--yes=text"],
            &["--yes=text", "--yes=text"],
            &["--seen"],
            &["-y"],
            &["--yes=all"],
            &["--yes="],
            &["--yes=dropped"],
            &["--seen", "2", "--yes=yes"],
        ];
        for bad in bad {
            assert_eq!(switch_flags(bad, false), None, "{bad:?}");
        }
        assert_eq!(switch_flags(&["--yes=dropped", "--yes=dropped"], true), None);
    }

    /// #2646: the claude `CLAUDE_PID` names is that pid and its start time, field 22 of its stat
    /// under the proc root. No `CLAUDE_PID`, an empty one, one that is no pid and a pid whose stat
    /// is not there each say why.
    #[test]
    fn the_mod_s_claude_is_claude_pid_and_its_start_time_or_why_not() {
        let root = std::env::temp_dir().join(format!("cockpit-claude-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("4242")).unwrap();
        let stat = "4242 (claude) S 1 4242 4242 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 987654 0\n";
        std::fs::write(root.join("4242/stat"), stat).unwrap();
        let unset: Result<String, String> = Err("CLAUDE_PID is not set".into());
        let gone = |p: &str| -> Result<String, String> { Err(format!("CLAUDE_PID {p:?} names no process whose start time can be read")) };
        let got = [None, Some(""), Some("4343"), Some("42x"), Some("4242")].map(|p| claude_mark(p, &root));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(got, [unset.clone(), unset, gone("4343"), gone("42x"), Ok("4242:987654".into())]);
    }

    /// #1817, #2290: a claude whose account mod is loaded, its mark naming the claude the pane runs,
    /// moves by its bill, and a pick that is its own login drops the bill. Neither restarts it.
    #[test]
    fn a_loaded_account_mod_takes_the_switch_or_drops_the_bill() {
        let mark = "loaded 4242:987654";
        assert_eq!(switch_way("3", Some("main"), mark, "", live), Ok(Way::Mod));
        assert_eq!(switch_way("3", Some("main"), mark, "on 2", live), Ok(Way::Mod));
        assert_eq!(switch_way("main", Some("main"), mark, "on 2", live), Ok(Way::Clear));
    }

    /// #2290: a loaded mark that names another claude, by its pid or by its start time, as after a
    /// crash, restarts the pane and says so, onto the login too.
    #[test]
    fn a_loaded_mark_of_another_claude_restarts_and_says_so() {
        let why = Ok(Way::Restart("its claude is not the one that loaded the account mod".into()));
        for mark in [
            "loaded 4243:987654",
            "loaded 4242:987655",
            "loaded 4242 987654",
            "loaded 4242",
            "loaded ",
        ] {
            assert_eq!(switch_way("3", Some("main"), mark, "", live), why, "{mark}");
            assert_eq!(switch_way("main", Some("main"), mark, "", live), why, "{mark}");
        }
    }

    /// #2290: a loaded mark with a pane whose claude cannot be read is the switch's error, not a
    /// restart: it cannot tell.
    #[test]
    fn a_loaded_mark_whose_claude_cannot_be_read_is_an_error() {
        let gone = || Err("claude process cannot be read".to_string());
        assert_eq!(
            switch_way("3", Some("main"), "loaded 4242:987654", "", gone),
            Err("claude process cannot be read".into())
        );
    }

    /// #1817, #2290: no mark, a mark it does not know, and a bare `loaded`, written before the
    /// mark named its claude, restart and say why, with no read of the pane's claude.
    #[test]
    fn a_claude_without_the_account_mod_restarts_and_says_why() {
        let none = Ok(Way::Restart("its claude has not loaded the account mod".into()));
        assert_eq!(switch_way("3", Some("main"), "", "", unread), none);
        assert_eq!(switch_way("3", Some("main"), "on", "", unread), none);
        assert_eq!(switch_way("3", Some("main"), "loaded", "", unread), none);
    }

    /// #2331: a mod the built-in guard holds off restarts the pane and names the guard, even onto
    /// the login.
    #[test]
    fn a_held_account_mod_restarts_and_names_the_guard() {
        let why = "Claude Code's built-in guard keeps the account mod off this pane's model requests";
        assert_eq!(switch_way("3", Some("main"), "held", "", unread), Ok(Way::Restart(why.into())));
        assert_eq!(switch_way("main", Some("main"), "held", "", unread), Ok(Way::Restart(why.into())));
    }

    /// #1817: a token the mod refused restarts the pane and names the refusal, even onto the login.
    #[test]
    fn a_refused_token_restarts_and_names_the_refusal() {
        let said = "refused 2 it was answered 401";
        let why = "the account mod refused 2's token: it was answered 401";
        assert_eq!(
            switch_way("3", Some("main"), "loaded 4242:987654", said, unread),
            Ok(Way::Restart(why.into()))
        );
        assert_eq!(
            switch_way("main", Some("main"), "loaded 4242:987654", said, unread),
            Ok(Way::Restart(why.into()))
        );
    }

    /// #1817: a refusal with no reason is no reading of what the mod said: the switch is refused,
    /// naming the option, rather than restarted on a reason made up for it.
    #[test]
    fn a_refusal_that_names_no_reason_is_an_error() {
        for said in ["refused 2", "refused 2 "] {
            let e = format!("@cockpit_bill_said reads \"{said}\", a refusal that names no reason");
            assert_eq!(switch_way("3", Some("main"), "loaded 4242:987654", said, unread), Err(e));
        }
    }

    #[test]
    fn each_account_says_closed_its_reading_or_none() {
        let open = format!("{}_40_{}_12_{}", T - 60, T + 3600, T + 86400);
        let full = format!("{}_100_{}_-_-", T - 60, T + 600);
        let reset = format!("{}_40_{}_-_-", T - 60, T - 600);
        let read = |n: &str| match n {
            "p1" => Ok(Some(open.clone())),
            "p22" => Ok(Some(full.clone())),
            "p3" => Ok(Some(reset.clone())),
            "p4" => Err("p4: Is a directory".to_string()),
            "p5" => Ok(Some("40_x".to_string())),
            _ => Ok(None),
        };
        let accounts = [
            ("p1", "/h/.claude"),
            ("p22", "/h/.claude-22"),
            ("p3", "/h/c3"),
            ("p4", "/h/.claude-4"),
            ("p5", "/h/.claude-5"),
            ("w", "/h/.claude-w"),
        ];
        assert_eq!(
            account_lines(&accounts, read, T),
            [
                "p1   /h/.claude     5h 60% 1h00m · 7d 88% 1d",
                "p22  /h/.claude-22  closed 11m · 5h 0% 10m",
                "p3   /h/c3          reset since its reading",
                "p4   /h/.claude-4   cannot read its reading: p4: Is a directory",
                "p5   /h/.claude-5   not a reading: \"40_x\"",
                "w    /h/.claude-w   no reading",
            ]
        );
    }

    /// #1815, #1817: the login window: after the pane's, named for the account, in home, the
    /// board's `accounts login` on its dir and its mark, each path one shell word, so the board
    /// outlives the login it runs.
    #[test]
    fn a_login_window_runs_the_boards_login_on_the_dir_and_its_mark() {
        let dir = "/h/a b's #x/.claude-4";
        let args = add_args("@3", "/h/a b's #x", 4, dir, "64769:42", "/o p/claude", "'/b/ct'").unwrap();
        let run = "exec '/b/ct' accounts login '/h/a b'\\''s #x/.claude-4' '64769:42'";
        assert_eq!(
            args,
            ["new-window", "-a", "-t", "@3", "-n", "add account 4", "-c", "/h/a b's ##x", run]
        );
        let eq = add_args("@3", "/h", 4, "/h/.claude-4", "1:2", "/o=p/claude", "'/b/ct'");
        assert!(eq.is_err_and(|e| e.contains("holds =")), "run_under's refusal");
    }

    #[test]
    fn a_window_for_an_account_sets_its_dir_and_runs_claude_in_the_folder() {
        let none = Path::new("/s/anthropic-none");
        let args = start_args("@3", "2", "/w/a b's #x", Some("/h/.claude-2's"), "/o p/claude", none).unwrap();
        let guard = r#"'cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"'"#;
        let run = format!(
            "exec /bin/sh -c {guard} sh '/w/a b'\\''s #x' {} env {STRIPPED} {}",
            r"'cockpit: claude for 2 did not start: /w/a b'\''s ##x is gone or can'\''t be entered'",
            r"'CLAUDE_CONFIG_DIR=/h/.claude-2'\''s' 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none' '/o p/claude'"
        );
        assert_eq!(args, ["new-window", "-a", "-t", "@3", "-c", "/w/a b's ##x", run.as_str()]);
        let default = start_args("@3", "main", "/w", None, "claude", none).unwrap();
        let unset = format!(
            r"'cockpit: claude for main did not start: /w is gone or can'\''t be entered' env {STRIPPED} -u CLAUDE_CONFIG_DIR 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none' 'claude'"
        );
        assert_eq!(
            default[6],
            format!("exec /bin/sh -c {guard} sh '/w' {unset}"),
            "the default dir runs unset"
        );
    }

    /// #1725: the switch respawns the pane itself, `-k`, in the folder, `#` doubled, with the line
    /// an account's window runs.
    #[test]
    fn a_switch_respawns_the_pane_with_the_accounts_line() {
        let none = Path::new("/s/anthropic-none");
        let args = switch_args("%5", "3", "/w/a b's #x", Some("/h/.claude-3"), "/o p/claude", none).unwrap();
        let start = start_args("@3", "3", "/w/a b's #x", Some("/h/.claude-3"), "/o p/claude", none).unwrap();
        assert_eq!(args[..6], ["respawn-pane", "-k", "-t", "%5", "-c", "/w/a b's ##x"]);
        assert_eq!(args[6], start[6], "the same line as the account's window");
        let eq = switch_args("%5", "3", "/w", None, "/o=p/claude", none);
        assert!(eq.is_err_and(|e| e.contains("holds =")), "run_under's refusal");
    }

    /// #1817: the setup-token step names how claude ended: its exit code, or the signal that
    /// ended it, a Ctrl-C's SIGINT among them.
    #[test]
    fn end_of_names_the_exit_or_the_signal() {
        use std::os::unix::process::ExitStatusExt;
        let st = std::process::ExitStatus::from_raw;
        assert_eq!(end_of(st(1 << 8)), "exit 1");
        assert_eq!(end_of(st(libc::SIGINT)), "signal 2");
    }
}
