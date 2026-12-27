//! A pane's own name, its `@cockpit_role` (#1408, #3064): what a name may be, that no two panes
//! hold one, and the write. `cockpit-tui name %N` is the menu's Name this pane, which
//! `scripts/tmux-rename pane` runs on the text the user typed. `cockpit-tui name --own` is the
//! command with which a Claude names its own pane, `cockpit-msg name`.
//!
//! A name an agent set has a mark, [`BY`]. A name with no mark is the user's, and no agent replaces
//! it: so is one from before the mark, or set by hand with `set-option`.
//!
//! The same command takes a description of what the Claude does now, [`DESC`], with a mark of its own,
//! as the name may be the user's. [`described`] is the one rule of its text.
use crate::data::{self, ROLE, agents};
use crate::store::{Held, hold};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// The mark of a name an agent set: that claude, as `@cockpit_claude_pid` names it, or [`KEPT`].
pub(crate) const BY: &str = "@cockpit_role_by";

/// What the pane's claude does now, in its words ([`described`]), the claude that set it, as [`BY`]
/// is of a name, and the branch its folder was on then, as [`branch_mark`] gives it.
pub(crate) const DESC: &str = "@cockpit_desc";
pub(crate) const DESC_BY: &str = "@cockpit_desc_by";
pub(crate) const DESC_BRANCH: &str = "@cockpit_desc_branch";

/// What an agent sets on its pane: each mark, and the options that go with the claude it names.
pub(crate) const OWNED: [(&str, &[&str]); 2] = [(BY, &[ROLE]), (DESC_BY, &[DESC, DESC_BRANCH])];

/// [`BY`] or [`DESC_BY`] of what an agent set, whose claude is about to be resumed in the pane, by a restart
/// (`fleet::gated_launch`) or a layout restore: the claude that resumes takes it over
/// (`hook::session::calls`), and the end of the one before does not match it.
pub(crate) const KEPT: &str = "kept";

/// The longest name a user can type, and the longest an agent can give.
const MAX: usize = 32;
const OWN_MAX: usize = 16;

/// The longest description, in terminal columns. A mark that takes no column of its own counts by the
/// second limit, in characters, so no text hides a long one.
const DESC_MAX: usize = 60;
const DESC_CHARS: usize = 2 * DESC_MAX;

/// How long a call waits for the names' lock: another call holds it for a few tmux calls.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// The one lock of every name's read and write, so two calls at once cannot both take a name: a
/// `flock` on the folder of the tmux server's socket, which each caller reaches.
fn lock() -> Result<Held, String> {
    let tmux = std::env::var("TMUX").unwrap_or_default();
    let dir = tmux.split(',').next().and_then(|s| std::path::Path::new(s).parent());
    let dir = dir.filter(|d| d.is_absolute()).ok_or("TMUX names no tmux server")?;
    let f = std::fs::File::open(dir).map_err(|e| format!("cannot open the tmux server's folder: {e}"))?;
    hold(f, libc::LOCK_EX, LOCK_WAIT).map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => format!("another call held the names for {} s", LOCK_WAIT.as_secs()),
        _ => format!("cannot lock the names: {e}"),
    })
}

/// Why `name` cannot be a pane's name. tmux reads `:` and `.` in a target as
/// session:window.pane, so they get words of their own. What is left holds nothing a format, a
/// style or a shell reads.
fn refused(name: &str) -> Option<&'static str> {
    let other = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '/');
    if name.contains([':', '.']) {
        Some("has no : or . in it")
    } else if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || name.contains(other) || name.len() > MAX {
        Some("is up to 32 letters, digits, - _ or /, from a letter or digit")
    } else {
        None
    }
}

/// `name` as two names are compared: small letters, with no space, `-` or `_`.
pub(crate) fn same(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `text` as a pane's description, the one rule of it: letters and digits of any language, spaces and
/// `. , : - _ / ( ) + & ? ! '`. A line break is a space and any other character goes, so what is left
/// holds nothing a tmux format or style reads, nor what ends a `"` in tmux or a shell. `Err` when
/// nothing is left, or when it is too long, which is not cut.
pub(crate) fn described(text: &str) -> Result<String, String> {
    let kept: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| c.is_alphanumeric() || " .,:-_/()+&?!'".contains(*c))
        .collect();
    let line = kept.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if !line.contains(char::is_alphanumeric) {
        return Err("a description is plain words, and this one has none".into());
    }
    if line.width() > DESC_MAX || line.chars().count() > DESC_CHARS {
        return Err(format!(
            "a description is up to {DESC_MAX} columns, and this one is {}",
            line.width()
        ));
    }
    Ok(line)
}

/// The branch the folder `dir` is on, as [`DESC_BRANCH`] keeps it: a sum of its name, so no name goes
/// into a tmux command or to the agent. None with no branch to read ([`data::fleet::branch_at`]).
pub(crate) fn branch_mark(dir: &str) -> Option<String> {
    data::fleet::branch_at(dir).map(|b| format!("{:016x}", crate::panel::prompts::fnv(&b)))
}

/// How a message names `pane`, or "the pane" when tmux cannot say, as `label_ask` in
/// scripts/lib/label.sh.
fn label(pane: &str) -> String {
    data::label_of(pane).map_or_else(|_| "the pane".into(), |l| l.spelled("·"))
}

/// Gives `pane` the name the user typed, or takes its name away for an empty one. `Err` is the
/// line that says why not. A name another pane holds is refused, and the line names that pane.
fn typed(pane: &str, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return data::tmux_write_said(&["set-option", "-pu", "-t", pane, ROLE, ";", "set-option", "-pqu", "-t", pane, BY])
            .map(drop)
            .map_err(|e| format!("could not clear the name of {}: {e}", label(pane)));
    }
    if let Some(why) = refused(name) {
        return Err(format!("a pane name {why}: {name}"));
    }
    let failed = |why: String| format!("could not name {} {name}: {why}", label(pane));
    let _held = lock().map_err(failed)?;
    let names = data::pane_names().map_err(failed)?;
    if let Some((id, held)) = names.iter().find(|(id, n)| id != pane && same(n) == same(name)) {
        return Err(format!("the name {held} is taken by {}", label(id)));
    }
    // the mark goes first: one left on a typed name would let the agent replace it
    let mut args = data::twice_q(pane, &[(BY, None)]);
    args.extend([";", "set-option", "-p", "-t", pane, ROLE, name]);
    data::tmux_write_said(&args)
        .map(drop)
        .map_err(|e| format!("could not name {} {name}: {e}", label(pane)))
}

/// `want`, or with a number when one of `taken` is the same name: `Builder` gives `Builder2`, and
/// `Builder1` counts up to `Builder2`. The letters are cut, never the number, to hold [`OWN_MAX`].
fn free(want: &str, taken: &[String]) -> String {
    let held = |n: &str| taken.iter().any(|t| same(t) == same(n));
    if !held(want) {
        return want.to_string();
    }
    let word = want.trim_end_matches(|c: char| c.is_ascii_digit());
    let from: u64 = want[word.len()..].parse().unwrap_or(1);
    (from + 1..)
        .map(|n| {
            let n = n.to_string();
            format!("{}{n}", &word[..word.len().min(OWN_MAX - n.len())])
        })
        .find(|n| !held(n))
        .unwrap_or_default()
}

/// Whether the claude `pid` runs one prompt and ends, `claude -p`. One whose arguments cannot be
/// read counts as not.
pub(crate) fn prints(pid: &str) -> bool {
    data::claude_argv_at(pid).is_some_and(|a| a.iter().take_while(|a| *a != "--").any(|a| a == "-p" || a == "--print"))
}

/// Gives the pane this process runs in the name `want`, for the claude it runs under, and the
/// description `desc` when there is one, and says the name it got ([`free`]), then the description as
/// it is stored. A name the user set stays: the claude hands it back to set the description alone. Only the pane's own claude may, the one its hooks named: no nested one, no
/// `claude -p` ([`prints`]). A subagent runs its commands in the same claude with the same
/// environment, so it cannot be told apart here. The write goes only while tmux still reads the
/// same claude and the name it found, or one an agent set.
fn own(want: &str, desc: Option<&str>) -> Result<String, String> {
    let desc = desc.map(described).transpose()?;
    let pane = std::env::var("TMUX_PANE").unwrap_or_default();
    if !crate::board::is_pane_id(&pane) {
        return Err("this is no tmux pane, so there is nothing to name".into());
    }
    if !data::acts(data::launch())? {
        return Err("a claude that another agent started does not name the pane".into());
    }
    let pid = agents::claude_pid().ok_or("no Claude Code runs this command, so it names no pane")?;
    if prints(&pid) {
        return Err("a claude -p does not name the pane".into());
    }
    let _held = lock()?;
    let unread = || format!("tmux did not answer for {pane}");
    let read = format!(
        "#{{pane_id}}\u{1f}#{{pane_pid}}\u{1f}#{{pid}}\u{1f}#{{@cockpit_claude_pid}}\u{1f}#{{{BY}}}\u{1f}#{{E:@cockpit_own}}\u{1f}#{{@cockpit_cwd}}\u{1f}#{{@cockpit_dir}}"
    );
    let said = data::tmux_said(&["display-message", "-p", "-t", &pane, &read]).map_err(|e| e.to_string())?;
    let said = data::pane_answer(&pane, &said).ok_or_else(unread)?;
    let [shell, server, claude, by, cockpits, cwd, dir] = said.split('\u{1f}').collect::<Vec<_>>()[..] else {
        return Err(unread());
    };
    if cockpits == "1" {
        return Err(format!("{pane} is a pane of cockpit's own, which has no name"));
    }
    let me = agents::hook_mark(&agents::proc_root(), &pid, shell, server).ok_or("this claude's process cannot be read")?;
    if claude != me {
        return Err(format!("cockpit's hooks did not name this claude as the one of {pane}"));
    }
    let (mine, others): (Vec<_>, Vec<_>) = data::pane_names()?.into_iter().partition(|(id, _)| *id == pane);
    let held = mine.first().map_or("", |(_, n)| n);
    let users = !held.is_empty() && by.is_empty();
    let name = if users && same(want) == same(held) {
        held.to_string()
    } else if users {
        return Err(format!(
            "the user named this pane {held}, so it keeps that name: give that name to set a description"
        ));
    } else if !want.starts_with(|c: char| c.is_ascii_uppercase())
        || !want.bytes().all(|b| b.is_ascii_alphanumeric())
        || want.len() > OWN_MAX
    {
        return Err(format!(
            "a name is up to {OWN_MAX} letters and digits, from a capital letter, such as Builder1"
        ));
    } else {
        free(want, &others.into_iter().map(|(_, n)| n).collect::<Vec<_>>())
    };
    // the mark first: a name without it would be the user's
    let mut sets = if name == held {
        Vec::new()
    } else {
        vec![(BY, Some(me.as_str())), (ROLE, Some(name.as_str()))]
    };
    // in the quotes tmux takes off the body's text: described leaves nothing that ends them
    let text = desc.as_ref().map(|d| format!("\"{d}\""));
    let folder = data::workdir::choose(&data::workdir::Candidates::from_options(dir, cwd)).dir;
    let branch = branch_mark(&folder);
    if text.is_some() {
        sets.extend([
            (DESC_BY, Some(me.as_str())),
            (DESC, text.as_deref()),
            (DESC_BRANCH, branch.as_deref()),
        ]);
    }
    if sets.is_empty() {
        return Ok(name);
    }
    let role = if users {
        "1".into()
    } else {
        format!("#{{||:#{{==:#{{{ROLE}}},}},#{{{BY}}}}}")
    };
    let when = format!("#{{&&:#{{==:#{{@cockpit_claude_pid}},{me}}},{role}}}");
    let body = format!(
        "{} ; display-message -p -t {pane} '#{{{ROLE}}}' ; display-message -p -t {pane} '#{{{DESC}}}'",
        data::twice_q(&pane, &sets).join(" ")
    );
    let got = data::tmux_write_said(&["if-shell", "-F", "-t", &pane, &when, &body]).map_err(|e| e.to_string())?;
    let mut got = got.lines();
    let named = got.next() == Some(name.as_str());
    let said = got.next();
    if named && desc.is_none() {
        Ok(name)
    } else if named && said == desc.as_deref() {
        Ok(format!("{name}\n{}", desc.unwrap_or_default()))
    } else {
        Err(format!("{pane} changed meanwhile, so it was not named: run it again"))
    }
}

/// What a session is told of its pane's name when it starts (`msg::start_note`).
#[derive(Debug, PartialEq, Eq)]
pub enum Named {
    No,
    Agent(String),
    User(String),
}

impl Named {
    /// The start note's words, `cmd` the launcher as one shell word. A path that needs no quotes goes
    /// in without them, as a permission rule names it (docs/pickers-and-menus.md). The user's name is
    /// data: it goes in with no backtick and no quote. `desc` is the pane's description, by
    /// [`described`].
    pub(crate) fn words(&self, cmd: &str, desc: Option<&str>) -> String {
        let cmd = word(cmd);
        let now = |n: &str| format!("run `{cmd} name {n} \"<what you do now>\"`, plain words, up to {DESC_MAX} characters");
        let mut words = match self {
            Named::No => format!(
                "This pane has no name. When you know your role or your work, {}. The name is CamelCase, up to {OWN_MAX} characters, a role first (Builder1), else the work (DockerInstall). Run it again with the same name when your task changes. Another name is only for unrelated work. Subagents never do this.",
                now("<Name>")
            ),
            Named::Agent(n) => format!(
                "This pane is named {n}. Keep the name, and when your task changes {}. Another name (CamelCase, up to {OWN_MAX} characters) is only for unrelated work.",
                now(n)
            ),
            Named::User(n) => {
                let shown = crate::pick::clean(n).replace(['`', '"'], "");
                let how = if refused(n).is_none() {
                    format!(" When your task changes, {}.", now(n))
                } else {
                    String::new()
                };
                format!("The user named this pane \"{shown}\". Leave the name as it is.{how}")
            }
        };
        if let Some(d) = desc {
            words.push_str(&format!(" Its description now is \"{d}\"."));
        }
        words
    }

    /// The line a prompt carries once after the branch changed ([`DESC_BRANCH`]). It names no branch, as
    /// a branch's name is not cockpit's text. With no name, or one a hand set that a shell could read,
    /// `<Name>` stands for it.
    pub(crate) fn remind(&self, cmd: &str) -> String {
        let n = match self {
            Named::Agent(n) | Named::User(n) if refused(n).is_none() => n.as_str(),
            _ => "<Name>",
        };
        let keep = if n == "<Name>" { "" } else { " Keep the name." };
        format!(
            "Cockpit: the branch has changed since this pane's description was written. If your task changed too, run `{} name {n} \"<what you do now>\"`.{keep}",
            word(cmd)
        )
    }
}

/// `cmd`, a launcher as one shell word, with no quotes when its path needs none.
fn word(cmd: &str) -> &str {
    let bare = cmd.trim_matches('\'');
    let plain = bare.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
    if plain { bare } else { cmd }
}

/// `cockpit-tui name %N <name>`: 0 once it is set, or cleared for an empty name. 1 with the line
/// for the client on stdout when it is not, and 2 for a usage error. `cockpit-tui name --own <Name>
/// [<description>]`: 0 with the name the pane got on stdout, and the description on a second line when
/// one was given, 1 with why nothing was set on stderr.
pub fn main(args: &[String]) -> i32 {
    let (pane, name, desc) = match args {
        [pane, name] => (pane, name, None),
        [pane, name, desc] if pane == "--own" => (pane, name, Some(desc.as_str())),
        _ => return usage(),
    };
    if pane == "--own" {
        return match own(name, desc) {
            Ok(got) => {
                crate::out::line(got);
                0
            }
            Err(why) => {
                crate::out::err_line(format_args!("cockpit-tui: name: {why}"));
                1
            }
        };
    }
    if !crate::board::is_pane_id(pane) {
        return usage();
    }
    match typed(pane, name) {
        Ok(()) => 0,
        Err(why) => {
            crate::out::line(why);
            1
        }
    }
}

fn usage() -> i32 {
    crate::out::err_line("cockpit-tui: name needs one pane id like %3 or --own, then the name");
    2
}
