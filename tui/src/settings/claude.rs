//! Cockpit's own entries in Claude Code (#3168): the hooks, the status line and the mod, for the main config
//! folder and each account's. `install.sh` judges them, says what a repair would change and makes it. Here is
//! no second copy of its rules.
use super::safe;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

/// One of the three, by its row of `install.sh --check --entries`.
struct Kind {
    row: &'static str,
    name: &'static str,
    about: &'static str,
}

const KINDS: [Kind; 3] = [
    Kind {
        row: "hooks",
        name: "Hooks",
        about: "They tell cockpit what each Claude does, so without them no window shows a state.",
    },
    Kind {
        row: "statusline",
        name: "Status line",
        about: "It gives cockpit each account's usage and each session's title.",
    },
    Kind {
        row: "mod",
        name: "Mod",
        about: "Cockpit's add-on in Claude Code: unsent text, a switch of account with no restart, and messages between panes.",
    },
];

/// A config folder of Claude Code: an account's by its name, or the main one, which `install.sh` finds itself.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Folder(Option<(String, PathBuf)>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Looking,
    /// Right, or nothing that is asked for here.
    Fine,
    Wrong,
}

/// What a repair takes, by the last field of a row.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Fix {
    Hooks,
    Line,
    /// The user's own status line stays, and runs after cockpit's.
    Wrap,
    Mod,
    /// A mod that the user turned off.
    ModOff,
}

impl Fix {
    fn of(word: &str) -> Option<Self> {
        Some(match word {
            "hooks" => Fix::Hooks,
            "statusline" => Fix::Line,
            "wrap" => Fix::Wrap,
            "mod" => Fix::Mod,
            "mod-off" => Fix::ModOff,
            _ => return None,
        })
    }

    fn args(self) -> &'static [&'static str] {
        match self {
            Fix::Hooks => &["--only=hooks"],
            Fix::Line => &["--only=statusline"],
            Fix::Wrap => &["--only=statusline", "--wrap-statusline"],
            Fix::Mod | Fix::ModOff => &["--only=mod"],
        }
    }

    /// The button's name, and its line.
    pub(super) fn button(self) -> (&'static str, &'static str) {
        match self {
            Fix::Hooks => ("Repair it", "Changes cockpit's own hooks. Yours stay."),
            Fix::Line => ("Set it", "Sets cockpit's status line, as there is none."),
            Fix::Wrap => ("Wrap it", "Your own line stays, and runs after cockpit's."),
            Fix::Mod => ("Install it", "Claude Code installs the mod from cockpit's folder."),
            Fix::ModOff => ("Turn it on", "You turned the mod off in Claude Code. This turns it on again."),
        }
    }
}

/// One row of the screen.
#[derive(Clone)]
pub(super) struct Part {
    pub name: String,
    pub about: &'static str,
    pub state: State,
    pub now: String,
    /// What to do about it by hand, or empty.
    pub right: String,
    pub fix: Option<Fix>,
    pub folder: Folder,
}

impl Folder {
    /// The folder's three rows, each with what `of` says of its row.
    fn parts(&self, of: impl Fn(&str) -> (State, String, String, Option<Fix>)) -> Vec<Part> {
        let part = |k: &Kind| {
            let (state, now, right, fix) = of(k.row);
            Part {
                name: match &self.0 {
                    Some((account, _)) => format!("{}, account {account}", k.name),
                    None => k.name.into(),
                },
                about: k.about,
                state,
                now,
                right,
                fix,
                folder: self.clone(),
            }
        };
        KINDS.iter().map(part).collect()
    }

    fn looking(&self) -> Vec<Part> {
        self.parts(|_| (State::Looking, "looking".into(), String::new(), None))
    }

    /// What `install.sh --check --entries` says of it.
    pub(super) fn look(&self) -> Vec<Part> {
        let said = match self.run(&["--check", "--entries"]) {
            Ok(said) => said,
            Err(why) => return self.parts(|_| (State::Wrong, format!("not checked: {}", one_line(&why)), String::new(), None)),
        };
        let rows: Vec<Vec<&str>> = said
            .lines()
            .map(|l| l.split('\t').collect())
            .filter(|r: &Vec<_>| r.len() == 5)
            .collect();
        self.parts(|name| {
            // a row for the hooks alone, as with no Claude Code here, is of all three
            let own = rows.iter().find(|r| r[1] == name);
            match own.or(rows.first()).map(Vec::as_slice) {
                Some([level, _, now, right, fix]) => {
                    let state = match (own.is_some(), *level) {
                        (true, "warn" | "fail") => State::Wrong,
                        _ => State::Fine,
                    };
                    (state, words(now), words(right), Fix::of(fix))
                }
                _ => (State::Wrong, "install.sh gave no answer".into(), String::new(), None),
            }
        })
    }

    /// `install.sh` with `args`: what it printed, or why it failed. It has a group of its own, so a popup that is
    /// closed does not end it half way. Its calls of claude have a time limit there.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let (mut c, shown) = crate::fleet::installer(self.0.as_ref().map(|(_, dir)| dir.as_path()))?;
        let out = c
            .args(args)
            .process_group(0)
            .output()
            .map_err(|e| format!("cannot run {shown}: {e}"))?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim_end_matches('\n').to_string();
        match (out.status.success(), text(&out.stderr)) {
            (true, _) => Ok(text(&out.stdout)),
            (false, why) if why.is_empty() => Err(format!("{shown} failed, {}", out.status)),
            (false, why) => Err(why),
        }
    }
}

/// Words of `install.sh` as they are shown, the home folder in them as `~`.
fn words(text: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let text = safe(text);
    if home.len() > 1 {
        text.replace(&format!("{home}/"), "~/")
    } else {
        text
    }
}

/// What it printed, its lines joined.
fn one_line(text: &str) -> String {
    let lines: Vec<String> = text.lines().map(|l| words(l.trim())).collect();
    lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The main folder and each account's, by the rule of `cockpit-tui accounts dirs`, or why there is no list of
/// the accounts.
fn folders() -> (Vec<Folder>, Option<String>) {
    use crate::data::accounts;
    let os = |k| std::env::var_os(k);
    let main = crate::data::config_dir_for(os("CLAUDE_CONFIG_DIR").as_deref(), os("HOME").as_deref());
    let main = main.and_then(|d| d.canonicalize().ok());
    let (found, why) = match accounts::read_with(&accounts::no_pool) {
        Ok(f) => (f.accounts, None),
        Err(why) => (vec![], Some(why)),
    };
    let others = found.into_iter().filter(|(_, dir)| Some(dir) != main.as_ref());
    let all = [None].into_iter().chain(others.map(Some)).map(Folder).collect();
    (all, why)
}

/// Every row before it is known, and what gives them once `install.sh` said it. Each folder is asked at the same
/// time, as claude takes a moment to start.
pub(super) fn look() -> (Vec<Part>, Receiver<Vec<Part>>) {
    let (all, why) = folders();
    let unread = why.map(|why| Part {
        name: "Accounts".into(),
        about: "The config folder of each account.",
        state: State::Wrong,
        now: format!("not checked: {}", one_line(&why)),
        right: String::new(),
        fix: None,
        folder: Folder(None),
    });
    let first = all.iter().flat_map(Folder::looking).chain(unread.clone()).collect();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let parts = std::thread::scope(|s| {
            let asked: Vec<_> = all.iter().map(|f| s.spawn(|| f.look())).collect();
            asked.into_iter().flat_map(|t| t.join().unwrap_or_default()).chain(unread).collect()
        });
        // the screen may be closed by now
        let _ = tx.send(parts);
    });
    (first, rx)
}

/// What a repair would change.
pub(super) struct Preview {
    pub part: Part,
    pub fix: Fix,
    /// What it does beside the lines of the file.
    pub notes: Vec<String>,
    /// The file's lines that change, as `diff -u` gives them.
    pub diff: Vec<String>,
    /// The sum of the file it is about. None when there is nothing to do.
    seen: Option<String>,
}

impl Preview {
    pub(super) fn of(part: &Part, fix: Fix) -> Result<Self, String> {
        let said = part
            .folder
            .run(&[&["--hooks", "--dry-run"], fix.args()].concat())
            .map_err(|why| one_line(&why))?;
        let (mut notes, mut diff, mut seen) = (vec![], Vec::<String>::new(), None);
        for l in said.lines() {
            if let Some(sum) = l.strip_prefix("seen ") {
                seen = Some(sum.trim().to_string());
            } else if let Some(note) = l.strip_prefix("dry-run: ") {
                let note = note
                    .strip_prefix("would ")
                    .map_or(words(note), |n| format!("it would {}", words(n)));
                let mut rest = note.chars();
                notes.extend(
                    rest.next()
                        .filter(|_| note != "nothing written")
                        .map(|c| format!("{}{}.", c.to_uppercase(), rest.as_str())),
                );
            } else if diff.len() < 2 {
                // the two lines that name the file
                diff.push(words(l));
            } else {
                diff.push(l.to_string());
            }
        }
        // the lines around a change are of the user's own hooks, and one can hold a token
        let (hidden, _) = crate::panel::redact::redact_clean(&diff.join("\n"));
        let diff = hidden.lines().map(safe).collect();
        Ok(Self {
            part: part.clone(),
            fix,
            notes,
            diff,
            seen,
        })
    }

    /// What it said when there is nothing to do.
    pub(super) fn said(&self) -> String {
        one_line(&self.diff.join("\n"))
    }

    pub(super) fn has_work(&self) -> bool {
        self.seen.is_some()
    }

    /// Makes the change, if the file is still the one that was shown.
    pub(super) fn make(&self) -> Result<String, String> {
        let seen = format!("--seen={}", self.seen.as_deref().unwrap_or_default());
        let said = self.part.folder.run(&[&["--hooks", seen.as_str()], self.fix.args()].concat());
        said.map(|t| one_line(&t)).map_err(|t| one_line(&t))
    }
}
