//! Cockpit's own entries in Claude Code (#3168): the hooks, the status line and the mod, for the main config
//! folder and each account's. `install.sh` judges them, says what a repair would change and makes it. Here is
//! no second copy of its rules.
use super::{no_secret, safe};
use crate::panel::redact::HIDDEN;
use serde_json::Value;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

/// One of the three, by its row of `install.sh --check --entries`.
struct Kind {
    row: &'static str,
    name: &'static str,
    about: &'static str,
}

const MOD: Kind = Kind {
    row: "mod",
    name: "Mod",
    about: "Cockpit's add-on in Claude Code: unsent text, a switch of account with no restart, and messages between panes.",
};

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
    MOD,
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
    /// A mod that is looked at once there are hooks.
    waits: bool,
    pub folder: Folder,
}

impl Part {
    /// Whether `other` is a row of the same Claude folder.
    pub(super) fn beside(&self, other: &Part) -> bool {
        self.folder == other.folder
    }

    /// As it is until `install.sh` said how it is now.
    pub(super) fn looking(&mut self) {
        (self.state, self.now, self.right, self.fix) = (State::Looking, "looking".into(), String::new(), None);
    }

    /// After a repair whose look did not ask claude: a mod that had to wait for the hooks has them now.
    pub(super) fn has_hooks(&mut self) {
        if std::mem::take(&mut self.waits) {
            self.now = "not looked at yet: Check all looks".into();
        }
    }
}

impl Folder {
    /// The folder's three rows, each with what `of` says of its row.
    fn parts(&self, of: impl Fn(&str) -> (State, String, String, String)) -> Vec<Part> {
        let part = |k: &Kind| {
            let (state, now, right, takes) = of(k.row);
            Part {
                name: match &self.0 {
                    Some((account, _)) => format!("{}, account {account}", k.name),
                    None => k.name.into(),
                },
                about: k.about,
                state,
                now,
                right,
                fix: Fix::of(&takes),
                waits: takes == "wait",
                folder: self.clone(),
            }
        };
        KINDS.iter().map(part).collect()
    }

    fn looking(&self) -> Vec<Part> {
        self.parts(|_| (State::Looking, "looking".into(), String::new(), String::new()))
    }

    /// What `install.sh --check --entries` says of it. When claude is not asked, the mod has a row only while it
    /// waits for the hooks.
    fn look(&self, ask_claude: bool) -> Vec<Part> {
        let args: &[&str] = if ask_claude {
            &["--check", "--entries"]
        } else {
            &["--check", "--entries", "--only=hooks"]
        };
        let said = match self.run(args) {
            Ok(said) => said,
            Err(why) => {
                return self.parts(|_| {
                    (
                        State::Wrong,
                        format!("not checked: {}", one_line(&why)),
                        String::new(),
                        String::new(),
                    )
                });
            }
        };
        let rows: Vec<Vec<&str>> = said
            .lines()
            .map(|l| l.split('\t').collect())
            .filter(|r: &Vec<_>| r.len() == 5)
            .collect();
        let mut all = self.parts(|name| {
            // a row for the hooks alone, as with no Claude Code here, is of all three
            let own = rows.iter().find(|r| r[1] == name);
            match own.or(rows.first()).map(Vec::as_slice) {
                Some([level, _, now, right, takes]) => {
                    let state = match (own.is_some(), *level) {
                        (true, "warn" | "fail") => State::Wrong,
                        _ => State::Fine,
                    };
                    (state, words(now), words(right), takes.to_string())
                }
                _ => (State::Wrong, "install.sh gave no answer".into(), String::new(), String::new()),
            }
        });
        if !ask_claude && rows.len() > 1 && !rows.iter().any(|r| r[1] == MOD.row) {
            all.retain(|p| p.about != MOD.about);
        }
        all
    }

    /// [`Folder::look`] on a thread of its own.
    pub(super) fn look_again(&self, ask_claude: bool) -> Receiver<Vec<Part>> {
        let (tx, rx) = channel();
        let folder = self.clone();
        // the screen may be closed by now
        std::thread::spawn(move || drop(tx.send(folder.look(ask_claude))));
        rx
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

/// Words of `install.sh` as they are shown, the home folder at the start of a word as `~`. A path in quotes is
/// of a line to paste and stays whole, as a shell expands no `~` there.
fn words(text: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let text = safe(text);
    if home.len() < 2 {
        return text;
    }
    let short = |w: &str| match w.strip_prefix(&home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => w.to_string(),
    };
    text.split(' ').map(short).collect::<Vec<_>>().join(" ")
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
        waits: false,
        folder: Folder(None),
    });
    let first = all.iter().flat_map(Folder::looking).chain(unread.clone()).collect();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let parts = std::thread::scope(|s| {
            let asked: Vec<_> = all.iter().map(|f| s.spawn(|| f.look(true))).collect();
            asked.into_iter().flat_map(|t| t.join().unwrap_or_default()).chain(unread).collect()
        });
        // the screen may be closed by now
        let _ = tx.send(parts);
    });
    (first, rx)
}

/// `json` as the preview shows it, laid out in lines, with every secret in it hidden. The lines around a change
/// are of the user's own hooks. Each text is judged as the text it is, not as JSON spells it, where the `n` of a
/// line break hides the start of the word behind it.
fn shown(json: &str) -> Result<String, String> {
    let mut v: Value = serde_json::from_str(json).map_err(|e| format!("install.sh gave no settings that can be read: {e}"))?;
    hide(&mut v, "");
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// Hides the secrets in `v`. `before` is what names it: its key and `=`, or in a list the word before it.
fn hide(v: &mut Value, before: &str) {
    let named = || no_secret(&format!("{before}abcdefgh")).ends_with(HIDDEN);
    match v {
        Value::String(_) | Value::Number(_) if named() => *v = HIDDEN.into(),
        Value::String(s) => *s = no_secret(s),
        Value::Array(all) => {
            let mut last = String::new();
            for v in all {
                let word = v.as_str().map(|s| format!("{s} ")).unwrap_or_default();
                hide(v, &last);
                last = word;
            }
        }
        Value::Object(all) => all.iter_mut().for_each(|(k, v)| hide(v, &format!("{k}="))),
        _ => {}
    }
}

/// How many lines stay around a change, and between how many changed lines a line for line look is made.
const AROUND: usize = 3;
const MOST: usize = 2000;

/// The lines of `new` and `old` that differ, with [`AROUND`] lines before and after each change.
fn changes(old: &str, new: &str) -> Vec<String> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = |(x, y): &(&&str, &&str)| x == y;
    let top = a.iter().zip(&b).take_while(same).count();
    let end = a[top..].iter().rev().zip(b[top..].iter().rev()).take_while(same).count();
    let (from, to) = (&a[top..a.len() - end], &b[top..b.len() - end]);
    let mut all: Vec<(char, String)> = a[..top].iter().map(|l| (' ', l.to_string())).collect();
    if from.len().max(to.len()) > MOST {
        all.extend(from.iter().map(|l| ('-', l.to_string())));
        all.extend(to.iter().map(|l| ('+', l.to_string())));
    } else {
        all.extend(crate::ask::rules::diff(&from.join("\n"), &to.join("\n")).0);
    }
    all.extend(a[a.len() - end..].iter().map(|l| (' ', l.to_string())));
    let near = |i: usize| {
        all[i.saturating_sub(AROUND)..all.len().min(i + AROUND + 1)]
            .iter()
            .any(|(c, _)| *c != ' ')
    };
    let mut out: Vec<String> = Vec::new();
    let mut left_out = false;
    for (i, (c, l)) in all.iter().enumerate() {
        if near(i) {
            // a line between two changes that are far apart
            out.extend((left_out && !out.is_empty()).then(|| "...".to_string()));
            out.push(crate::pick::clean(&format!("{c}{l}")));
        }
        left_out = !near(i);
    }
    out
}

/// What a repair would change.
pub(super) struct Preview {
    pub part: Part,
    pub fix: Fix,
    /// What it does beside the lines of the file.
    pub notes: Vec<String>,
    /// The file's lines that change and some around them, each after a `+`, a `-` or a blank.
    pub diff: Vec<String>,
    /// What it says when there is nothing to do.
    pub said: String,
    /// The sum of the file it is about. None when there is nothing to do.
    seen: Option<String>,
}

impl Preview {
    pub(super) fn of(part: &Part, fix: Fix) -> Result<Self, String> {
        let said = part
            .folder
            .run(&[&["--hooks", "--dry-run", "--entries"], fix.args()].concat())
            .map_err(|why| one_line(&why))?;
        let (mut notes, mut said_too, mut seen) = (vec![], vec![], None);
        let (mut before, mut after) = (String::new(), String::new());
        for l in said.lines() {
            if let Some(sum) = l.strip_prefix("seen ") {
                seen = Some(sum.trim().to_string());
            } else if let Some(json) = l.strip_prefix("before    ") {
                before = shown(json)?;
            } else if let Some(json) = l.strip_prefix("after     ") {
                after = shown(json)?;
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
            } else {
                said_too.push(l);
            }
        }
        Ok(Self {
            part: part.clone(),
            fix,
            notes,
            diff: changes(&before, &after),
            said: one_line(&said_too.join("\n")),
            seen,
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Made-up secrets, each where JSON's own spelling could hide it from the redaction.
    #[test]
    fn a_secret_in_a_shown_change_is_hidden() {
        let own = |line: &str| serde_json::json!({ "statusLine": { "command": line } }).to_string();
        let look = |a: &str, b: &str| changes(&shown(a).unwrap(), &shown(b).unwrap()).join("\n");
        let line = "token=madeup11 my-line --token \"two madeup22\" x\npassword=madeup33 http://me:madeup66@host/";
        let said = look(&own(line), &own(&format!("{{\n{line}\n}}; }} 4>&1")));
        assert!(!said.contains("madeup"), "{said}");
        assert!(
            said.contains(r#"{\ntoken=[hidden] my-line --token \"[hidden]\" x\npassword=[hidden] http://[hidden]@host/\n}; }"#),
            "{said}"
        );
        // by the key, by the word before it in a list, and a line that changes only in what is hidden
        let named = |s: &str| format!(r#"{{"hooks":{{"api_key":"{s}","args":["--token","{s}","--all"]}}}}"#);
        assert!(!shown(&named("madeup44")).unwrap().contains("madeup"));
        assert_eq!(look(&named("madeup44"), &named("madeup55")), "");
    }
}
