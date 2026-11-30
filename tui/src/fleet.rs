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

/// `cockpit-tui accounts` (#1603): each account in `@cockpit_accounts`, in its order, as
/// [`account_lines`] says it. Exit 1, the reason on stderr, when the option lists no account, is
/// refused or cannot be read, or when there is no state folder, and 2 for an argument.
pub fn accounts_main(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("cockpit-tui: accounts takes no argument");
        return 2;
    }
    let listed = match crate::data::accounts::read() {
        Ok(l) if !l.is_empty() => l,
        Ok(_) => {
            eprintln!("cockpit-tui: accounts: @cockpit_accounts lists no account");
            return 1;
        }
        Err(e) => {
            eprintln!("cockpit-tui: accounts: {e}");
            return 1;
        }
    };
    let var = |k: &str| std::env::var(k).ok();
    let root = match crate::msg::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cockpit-tui: accounts: {e}");
            return 1;
        }
    };
    let names: Vec<&str> = listed.iter().map(|(n, _)| n.as_str()).collect();
    let read = |n: &str| crate::data::accounts::reading(&root, n);
    for l in account_lines(&names, read, crate::data::sessions::now()) {
        println!("{l}");
    }
    0
}

/// #1603: one line per account in `names`: its name, padded to the longest, then `closed 2h10m`
/// while [`closed_for`](crate::data::accounts::closed_for) keeps it closed, then its newest
/// reading as a tile draws it. `no reading` for an account with none, and `reset since its
/// reading` for one whose every window has reset since. A file that cannot be read, or whose text
/// is not a reading, says so with the text.
pub fn account_lines(names: &[&str], reading: impl Fn(&str) -> Result<Option<String>, String>, now: u64) -> Vec<String> {
    use crate::data::{Allowance, Lines, accounts::closed_for, reading_fields};
    let w = names.iter().map(|n| n.len()).max().unwrap_or(0);
    names
        .iter()
        .map(|&n| {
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
            format!("{n:<w$}  {text}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::account_lines;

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
        assert_eq!(
            account_lines(&["p1", "p22", "p3", "p4", "p5", "w"], read, T),
            [
                "p1   5h 60% 1h00m · 7d 88% 1d",
                "p22  closed 11m · 5h 0% 10m",
                "p3   reset since its reading",
                "p4   cannot read its reading: p4: Is a directory",
                "p5   not a reading: \"40_x\"",
                "w    no reading",
            ]
        );
    }
}
