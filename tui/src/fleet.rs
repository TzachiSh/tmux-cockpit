//! The fleet's two headless forms and the widths a row is drawn at. The widths
//! stay because `--rows` consumers size columns from them.
use crate::data::{Pane, State, fmt_dur};
use crate::theme::Theme;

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
    eprintln!("cockpit-tui: workdir [--source] needs one pane id like %3");
    2
}

/// `cockpit-tui workdir [--source] %N` (#500): the board's `dir` for that pane, alone on
/// one line, for scripts; with `--source`, `dir<TAB>source` (#1343). Exit 1 and nothing on
/// stdout when the pane is not there, is not an agent's or its dir is not on disk; exit 2
/// for a missing or malformed id.
pub fn workdir_main(args: &[String]) -> i32 {
    let ok = |p: &String| {
        p.strip_prefix('%')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let (source, args) = match args {
        [flag, rest @ ..] if flag == "--source" => (true, rest),
        _ => (false, args),
    };
    let [pane] = args else { return usage() };
    if !ok(pane) {
        return usage();
    }
    match crate::data::workdir(pane) {
        Some(w) if source => println!("{}\t{}", w.dir, w.source.as_str()),
        Some(w) => println!("{}", w.dir),
        None => return 1,
    }
    0
}

fn pane_usage() -> i32 {
    eprintln!("cockpit-tui: pane needs one name, with no newline or \\x1f in it");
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
        eprintln!("cockpit-tui: tmux is not reachable");
        return 1;
    };
    match ids.as_slice() {
        [id] => {
            println!("{id}");
            0
        }
        [] => {
            eprintln!("cockpit-tui: no pane is named {name}");
            1
        }
        _ => {
            eprintln!("cockpit-tui: {} panes are named {name}: {}", ids.len(), ids.join(" "));
            3
        }
    }
}

fn label_usage() -> i32 {
    eprintln!("cockpit-tui: label needs one pane id like %3");
    2
}

/// `cockpit-tui label %N` (#1407): how a message names that pane, `session:window · title`,
/// cleaned for the terminal, alone on one line, for the shell's `label_ask`
/// (`scripts/lib/label.sh`). Any pane, an agent's or not. Always `·`, as the shell's own notes
/// spell it. Exit 1 and nothing on stdout when the pane is gone or tmux is not reachable;
/// exit 2 for a missing or malformed id, or a second argument.
pub fn label_main(args: &[String]) -> i32 {
    let [pane] = args else { return label_usage() };
    if !crate::panel::is_pane(pane) {
        return label_usage();
    }
    match crate::data::label_of(pane) {
        Some(l) => {
            println!("{}", l.spelled("·"));
            0
        }
        None => 1,
    }
}

/// `cockpit-tui accounts` (#1603): each account, its config folder (#1814), in their order, as
/// [`account_lines`] says it, then on stderr each folder it skipped and why. `accounts menu %N
/// <client>` shows those lines as a menu on the client, and `accounts start <name> %N` opens the
/// account's window (#1724). Exit 1, the reason on stderr, when there is no
/// account, when there is no state folder, when the claude path holds `=` or starts with `-`, or
/// when tmux refuses the menu or the window, and 2 for any other arguments.
pub fn accounts_main(args: &[String]) -> i32 {
    let ok_client = |c: &str| !c.is_empty() && !c.chars().any(char::is_control);
    let run = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => accounts_list(),
        ["menu", pane, client] if crate::panel::is_pane(pane) && ok_client(client) => accounts_menu(pane, client),
        ["start", name, pane] if crate::panel::is_pane(pane) => accounts_start(name, pane),
        _ => {
            eprintln!("cockpit-tui: accounts: usage: cockpit-tui accounts [menu %N <client> | start <name> %N]");
            return 2;
        }
    };
    match run {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("cockpit-tui: accounts: {e}");
            1
        }
    }
}

/// #1814: [`listed_lines`] on stdout, then a line on stderr for each `.claude` or `.claude-…`
/// entry that is no account, with why, so one that looks like an account says why it is not. A
/// script that reads the list gets the accounts alone. With no account, the skipped come before
/// the reason.
fn accounts_list() -> Result<(), String> {
    let found = crate::data::accounts::read()?;
    let lines = listed_lines(found.accounts);
    if let Ok((_, lines)) = &lines {
        lines.iter().for_each(|l| println!("{l}"));
    }
    for (p, why) in &found.skipped {
        eprintln!("cockpit-tui: accounts: skipped {}: {why}", crate::store::shown(p));
    }
    lines.map(drop)
}

/// The names of `listed`, the accounts, with [`account_lines`] for them, or why there are none.
fn listed_lines(listed: Vec<(String, std::path::PathBuf)>) -> Result<(Vec<String>, Vec<String>), String> {
    if listed.is_empty() {
        return Err("no account: no ~/.claude folder, and no ~/.claude-<name> holding a login".into());
    }
    let var = |k: &str| std::env::var(k).ok();
    let root = crate::msg::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?;
    let shown: Vec<(&str, String)> = listed.iter().map(|(n, d)| (n.as_str(), crate::store::shown(d))).collect();
    let read = |n: &str| crate::data::accounts::reading(&root, n);
    let lines = account_lines(
        &shown.iter().map(|(n, d)| (*n, d.as_str())).collect::<Vec<_>>(),
        read,
        crate::data::sessions::now(),
    );
    Ok((listed.into_iter().map(|(n, _)| n).collect(), lines))
}

/// #1724: [`menu_rows`] as a menu on `client`, over `pane`. tmux shows it and answers at once, so
/// an exit 1 here is tmux refusing the menu's arguments or target, not the user's choice.
fn accounts_menu(pane: &str, client: &str) -> Result<(), String> {
    let (names, lines) = listed_lines(crate::data::accounts::read()?.accounts)?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let rows = menu_rows(&names, &lines, pane);
    let mut args = vec![
        "display-menu",
        "-c",
        client,
        "-t",
        pane,
        "-T",
        "#[align=centre] start claude as ",
        "-x",
        "C",
        "-y",
        "C",
    ];
    args.extend(rows.iter().flatten().map(String::as_str));
    crate::data::tmux_write(&args)
        .map(drop)
        .ok_or_else(|| "tmux showed no menu".to_string())
}

/// #1724: the menu's rows, one per account in `names`: its line after a space (tmux draws an item
/// whose name starts with `-` dim and runs nothing for it, and a name may start so), `#` doubled
/// as tmux reads the name as a format; `1` to `9` for the first nine and no key after; and
/// `accounts start` on the account and `pane`, run with `-E` so a start that fails shows its
/// reason as well as its exit status. The command holds the name and the pane id, which
/// hold nothing tmux or sh reads, and the binary's path, which waits in `@cockpit_tui_cmd`:
/// display-menu expands the command once, `##` to `#`, and run-shell expands it again after
/// tmux parsed it, so no path is parsed as a command (#1071).
pub fn menu_rows(names: &[&str], lines: &[String], pane: &str) -> Vec<[String; 3]> {
    let key = |i: usize| if i < 9 { (i + 1).to_string() } else { String::new() };
    let start = |n: &str| format!("run-shell -b -E \"##{{@cockpit_tui_cmd}} accounts start {n} {pane}\"");
    names
        .iter()
        .zip(lines)
        .enumerate()
        .map(|(i, (n, l))| [format!(" {}", crate::branch::fesc(l)), key(i), start(n)])
        .collect()
}

/// #1724: a window for account `name`, as [`start_args`] builds it, after `pane`'s window and in
/// the folder the pane works in ([`pane_work`](crate::data::pane_work)). The account whose dir is
/// Claude Code's default, `~/.claude`, runs with `CLAUDE_CONFIG_DIR` unset, as the board names
/// that account for a pane whose hooks saw none: set, Claude Code would look for its global config
/// in that dir and not in home. [`run_under`](crate::data::accounts::run_under) builds the command
/// and says which claude paths it refuses.
fn accounts_start(name: &str, pane: &str) -> Result<(), String> {
    let listed = crate::data::accounts::read()?.accounts;
    let (_, dir) = listed
        .iter()
        .find(|(n, _)| n == name)
        .ok_or_else(|| format!("{name:?} is not an account"))?;
    let text = dir.to_str().ok_or_else(|| format!("{}: not UTF-8", dir.display()))?;
    let default = std::fs::canonicalize(crate::data::default_config_dir()).ok();
    let set = (default.as_ref() != Some(dir)).then_some(text);
    let at = crate::data::tmux(&["display-message", "-p", "-t", pane, "#{window_id}\u{1f}#{pane_current_path}"]).unwrap_or_default();
    let (win, cwd) = at
        .trim_end_matches('\n')
        .split_once('\u{1f}')
        .filter(|(w, _)| w.starts_with('@'))
        .ok_or_else(|| format!("{pane} is not there"))?;
    let work = crate::data::pane_work(pane, cwd).0;
    let args = start_args(win, &work.dir, set, &crate::panel::request::claude_path())?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    crate::data::tmux_write(&args)
        .map(drop)
        .ok_or_else(|| format!("tmux opened no window for {name}"))
}

/// #1724: new-window's arguments for an account: after window `win`, in `path` (`#` doubled, as
/// tmux reads `-c` as a format), running `claude` under `dir`, or Claude Code's default for
/// `None` ([`run_under`](crate::data::accounts::run_under)).
pub fn start_args(win: &str, path: &str, dir: Option<&str>, claude: &str) -> Result<Vec<String>, String> {
    let run = crate::data::accounts::run_under(dir, claude)?;
    let at = crate::branch::fesc(path);
    Ok(["new-window", "-a", "-t", win, "-c", at.as_str(), run.as_str()]
        .map(String::from)
        .to_vec())
}

/// #1603: one line per account in `accounts`, a name and its folder as shown: its name and its
/// folder (#1814), each padded to the longest, then `closed 2h10m` while
/// [`closed_for`](crate::data::accounts::closed_for) keeps it closed, then its newest reading as
/// a tile draws it. `no reading` for an account with none, and `reset since its reading` for one
/// whose every window has reset since. A file that cannot be read, or whose text is not a
/// reading, says so with the text.
pub fn account_lines(accounts: &[(&str, &str)], reading: impl Fn(&str) -> crate::data::accounts::Kept, now: u64) -> Vec<String> {
    use crate::data::{Allowance, Lines, accounts::closed_for, reading_fields};
    let w = accounts.iter().map(|(n, _)| n.chars().count()).max().unwrap_or(0);
    let dw = accounts.iter().map(|(_, d)| d.chars().count()).max().unwrap_or(0);
    accounts
        .iter()
        .map(|&(n, d)| {
            let text = match reading(n) {
                Err(e) => format!("cannot read its reading: {e}"),
                Ok(None) => "no reading".to_string(),
                Ok(Some(r)) if reading_fields(&r).is_none() => format!("not a reading: {r:?}"),
                Ok(Some(r)) => {
                    let closed = closed_for(&r, now).map(|s| format!("closed {}", fmt_dur(s)));
                    let drawn = Allowance::parse(&r, now, Lines::NONE).map(|a| crate::board::allow_parts(&a));
                    let parts: Vec<String> = closed.into_iter().chain(drawn.into_iter().flatten().map(|(s, _)| s)).collect();
                    if parts.is_empty() {
                        "reset since its reading".to_string()
                    } else {
                        parts.join(" · ")
                    }
                }
            };
            format!("{n:<w$}  {d:<dw$}  {text}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{account_lines, menu_rows, start_args};

    const T: u64 = 1_793_700_000;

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

    #[test]
    fn a_menu_row_shows_each_accounts_line_and_starts_it_on_the_pane() {
        let full = format!("{}_100_{}_-_-", T - 60, T + 600);
        let read = |n: &str| if n == "p1" { Ok(Some(full.clone())) } else { Ok(None) };
        let names: Vec<String> = (1..=10).map(|i| format!("p{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let dirs: Vec<String> = (1..=10).map(|i| format!("/h/.claude-{i}")).collect();
        let accounts: Vec<(&str, &str)> = names.iter().zip(&dirs).map(|(n, d)| (*n, d.as_str())).collect();
        let rows = menu_rows(&names, &account_lines(&accounts, read, T), "%5");
        assert_eq!(
            rows[0],
            [
                " p1   /h/.claude-1   closed 11m · 5h 0% 10m",
                "1",
                "run-shell -b -E \"##{@cockpit_tui_cmd} accounts start p1 %5\""
            ]
        );
        assert_eq!(rows[1][..2], [" p2   /h/.claude-2   no reading", "2"]);
        assert_eq!(
            (rows.len(), rows[8][1].as_str(), rows[9][1].as_str()),
            (10, "9", ""),
            "a key for the first nine"
        );
        let named = menu_rows(&["p1"], &["p1  #(rm -rf ~)".to_string()], "%5");
        assert_eq!(named[0][0], " p1  ##(rm -rf ~)", "a line is a format");
        let dash = menu_rows(&["-w"], &["-w  no reading".to_string()], "%5");
        assert_eq!(dash[0][0], " -w  no reading", "a name may start with -, which tmux draws dim");
    }

    #[test]
    fn a_window_for_an_account_sets_its_dir_and_runs_claude_in_the_folder() {
        let args = start_args("@3", "/w/a b's #x", Some("/h/.claude-2's"), "/o p/claude").unwrap();
        let run = "env 'CLAUDE_CONFIG_DIR=/h/.claude-2'\\''s' '/o p/claude'";
        assert_eq!(args, ["new-window", "-a", "-t", "@3", "-c", "/w/a b's ##x", run]);
        let default = start_args("@3", "/w", None, "claude").unwrap();
        assert_eq!(default[6], "env -u CLAUDE_CONFIG_DIR 'claude'", "the default dir runs unset");
    }
}
