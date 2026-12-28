//! A pane's own name, its `@cockpit_role` (#1408, #3064): what a name may be, that no two panes
//! of one project hold one (#3110), which pane a name means ([`holders`]), and the write. `cockpit-tui name %N` is the menu's Name this pane, which
//! `scripts/tmux-rename pane` runs on the text the user typed. `cockpit-tui name --own` is the
//! command with which a Claude names its own pane, `cockpit-msg name`.
//!
//! A name an agent set has a mark, [`BY`]. A name with no mark is the user's, and no agent replaces
//! it: so is one from before the mark, or set by hand with `set-option` on a pane with no name. A
//! `set-option` over an agent's name leaves its mark, so that name still counts as the agent's.
//!
//! The same command takes a description of what the Claude does now, [`DESC`], with a mark of its own,
//! as the name may be the user's. [`described`] is the one rule of its text.
//!
//! Every write that depends on whose name or description a pane holds tests it in its own tmux call
//! ([`if_agents`], [`own`], [`restored`]), as a name can be typed between any read and the write.
use crate::data::{self, ROLE, WriteError, agents};
use crate::store::{Held, hold};
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;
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

/// 1 for a pane whose name or description was set by the claude its hooks named, as a tmux format, else 0.
pub(crate) const ITS: &str = "#{||:#{?#{@cockpit_role_by},#{==:#{@cockpit_role_by},#{@cockpit_claude_pid}},0},#{?#{@cockpit_desc_by},#{==:#{@cockpit_desc_by},#{@cockpit_claude_pid}},0}}";

/// The longest name a user can type, and the longest an agent can give.
pub(crate) const MAX: usize = 32;
pub(crate) const OWN_MAX: usize = 16;

/// The longest description, in terminal columns. A mark that takes no column of its own counts by the
/// second limit, in characters, so no text hides a long one.
pub(crate) const DESC_MAX: usize = 60;
const DESC_CHARS: usize = 2 * DESC_MAX;

/// How long a call waits for the names' lock: another call holds it for a few tmux calls.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// The one lock under which a pane gets a new name, so two calls at once cannot both take one: a
/// `flock` on the folder of the tmux server's socket, which each caller reaches.
fn lock() -> Result<Held, String> {
    let socket = data::tmux_said(&["display-message", "-p", "#{socket_path}"]).map_err(|e| e.to_string())?;
    let dir = std::path::Path::new(socket.trim_end_matches('\n')).parent();
    let dir = dir.filter(|d| d.is_absolute()).ok_or("tmux did not say where its socket is")?;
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

/// A pane where a name is looked up: one of [`data::pane_names`], or of the list a message goes by.
pub(crate) trait Holder {
    fn name(&self) -> &str;
    fn project(&self) -> Option<&str>;

    /// Its name as `project/Name`, the project by its last folder. None with no name or no project.
    fn far(&self) -> Option<String> {
        let project = self.project().filter(|_| !self.name().is_empty())?;
        Some(format!("{}/{}", crate::panel::project::name(project), self.name()))
    }
}

impl Holder for data::NamedPane {
    fn name(&self) -> &str {
        &self.name
    }
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The panes of `all` that `to` means to a reader in the project `mine` (#3110), names compared as
/// [`same`] does. A bare name means those of the reader's own project, else any other's.
/// `project/Name` means those of a project of that name. A user's name can hold a `/`, so a text that
/// is both means all of them. More than one is for the caller to refuse: none is taken by a guess.
pub(crate) fn holders<'a, T: Holder>(all: &'a [T], mine: Option<&str>, to: &str) -> Vec<&'a T> {
    let want = same(to);
    let bare = |p: &T| !want.is_empty() && same(p.name()) == want;
    let own = |p: &T| mine.is_some() && p.project() == mine;
    let near = all.iter().any(|p| bare(p) && own(p));
    all.iter()
        .filter(|p| bare(p) && (own(p) || !near) || p.far().is_some_and(|f| same(&f) == want))
        .collect()
}

/// Whether two panes are in one project. One whose project is not known counts as in every one, so
/// it never hides a second holder of a name.
pub(crate) fn one_project(a: Option<&str>, b: Option<&str>) -> bool {
    a.is_none() || b.is_none() || a == b
}

/// The other named panes of `pane`'s project, among which its name must be the only one.
fn beside<'a>(names: &'a [data::NamedPane], pane: &str) -> impl Iterator<Item = &'a data::NamedPane> {
    let mine = names.iter().find(|p| p.id == pane).and_then(|p| p.project());
    names
        .iter()
        .filter(move |p| p.id != pane && !p.name.is_empty() && one_project(p.project(), mine))
}

/// `text` as a pane's description, the one rule of it: letters and digits of any language with their marks
/// ([`is_mark`]), spaces and
/// `. , : - _ / ( ) + & ? ! '`. A line break is a space and any other character goes, so what is left
/// holds nothing a tmux format or style reads, nor what ends a `"` in tmux or a shell. `Err` when
/// nothing is left, or when it is too long, which is not cut.
pub(crate) fn described(text: &str) -> Result<String, String> {
    let kept: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| c.is_alphanumeric() || is_mark(*c) || " .,:-_/()+&?!'".contains(*c))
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

/// Whether `c` is a mark written on the letter before it, as a Thai tone or an accent apart from its
/// letter: the two are one symbol on screen. A joiner, a tag, a variation selector and an emoji's
/// skin tone join a letter too, and are no marks of one. A direction character joins none.
fn is_mark(c: char) -> bool {
    let other =
        matches!(c, '\u{034F}' | '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0000}'..='\u{E0FFF}');
    !other && !c.is_ascii() && format!("a{c}").graphemes(true).count() == 1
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

/// The test and the body, for `if-shell -F`, of the writes `sets` on `pane` that are only for what
/// an agent set: they are made while its mark `by`, one of [`OWNED`]'s, is one of `who`, read in the same
/// call, so a name the user typed meanwhile stays.
pub(crate) fn if_agents(pane: &str, by: &str, who: &[String], sets: &[(&str, Option<&str>)]) -> (String, String) {
    // a mark is a pid and a start time, or a word: one a format would read otherwise matches none
    let plain = |m: &&String| m.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':') || *m == CLAUDE_NOW;
    let is = who
        .iter()
        .filter(plain)
        .fold("0".to_string(), |t, m| format!("#{{||:{t},#{{==:#{{{by}}},{m}}}}}"));
    (format!("#{{&&:#{{{by}}},{is}}}"), data::twice_q(pane, sets).join(" "))
}

/// [`if_agents`] of the writes that take off what goes with the mark `by`, and the mark.
pub(crate) fn agents_off(pane: &str, by: &str, who: &[String]) -> (String, String) {
    let set = OWNED.iter().find(|(b, _)| *b == by).map_or(&[][..], |(_, s)| s);
    let off: Vec<_> = set.iter().copied().chain([by]).map(|o| (o, None)).collect();
    if_agents(pane, by, who, &off)
}

/// The claude the pane's hooks named, as one of [`if_agents`]' marks: tmux reads it at the write.
pub(crate) const CLAUDE_NOW: &str = "#{@cockpit_claude_pid}";

/// Gives `pane`, which a layout restore just made, its saved `name`, an agent's or the user's, and
/// says why not. The names are read again here, under the lock, as a claude can have taken this one
/// since the restore looked. A pane named meanwhile keeps that name.
pub(crate) fn restored(pane: &str, name: &str, agents: bool) -> Result<(), WriteError> {
    let _held = lock().map_err(WriteError::Refused)?;
    let names = data::pane_names().map_err(WriteError::Refused)?;
    if let Some(p) = beside(&names, pane).find(|p| same(&p.name) == same(name)) {
        return Err(WriteError::Refused(format!("the name {} is taken by {}", p.name, label(&p.id))));
    }
    // a name set by hand may end in `;`, which tmux would read as the end of the command (#1908)
    put_back(pane, ROLE, &crate::branch::semi_esc(name.to_string()), agents.then_some(BY))?;
    window_looks(pane);
    Ok(())
}

/// Has tmux work out the name of `pane`'s window, by the format cockpit.tmux sets: it looks only after
/// the active pane has printed, and a pane named from outside may be idle. An `automatic-rename` set
/// to on marks the window. It is set and taken off in one call, and only while it is on and the
/// window has none of its own: tmux refuses `-o` on one that has, and drops the unset after it. The
/// unset goes twice with `-q`, as a cut one would leave the `on` ([`data::twice_q`], #2774). A
/// call that fails leaves the old name until the pane prints, and the pane has its name all the same.
/// It is a call of its own, as that refusal would fail the call it is part of.
pub(crate) fn window_looks(pane: &str) {
    let off = format!("set-option -wqu -t {pane} automatic-rename");
    let mark = format!("set-option -wo -t {pane} automatic-rename on ; {off} ; {off}");
    let _ = data::tmux_write_said(&["if-shell", "-F", "-t", pane, "#{automatic-rename}", &mark]);
}

/// The same of its saved description, by [`described`].
pub(crate) fn restored_desc(pane: &str, desc: &str) -> Result<(), WriteError> {
    put_back(pane, DESC, desc, Some(DESC_BY))
}

/// Sets `opt` of `pane` to `value` when it has none, with the mark `by` for one an agent set.
fn put_back(pane: &str, opt: &str, value: &str, by: Option<&str>) -> Result<(), WriteError> {
    let free = format!("#{{==:#{{{opt}}},}}");
    // a claude that has started by now took no name over at its start, so it is the mark at once
    let keep = by.map(|by| format!("set-option -pqF -t {pane} {by} '#{{?{CLAUDE_NOW},{CLAUDE_NOW},{KEPT}}}'"));
    let mut args = Vec::new();
    if let Some(keep) = &keep {
        // first, as a name with no mark is the user's
        args.extend(["if-shell", "-F", "-t", pane, &free, keep, ";"]);
    }
    // -o: refused on a pane that has one
    args.extend(["set-option", "-po", "-t", pane, opt, value]);
    data::tmux_write_said(&args).map(drop).map_err(|e| match e {
        // the call opens with an if-shell for an agent's
        WriteError::Late(_) => WriteError::Late("set-option".into()),
        WriteError::Refused(s) => WriteError::Refused(format!("tmux: {s}")),
    })
}

/// Gives `pane` the name the user typed, or takes its name away for an empty one. `Err` is the
/// line that says why not. A name another pane of its project holds is refused, and the line names
/// that pane.
fn typed(pane: &str, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return data::tmux_write_said(&["set-option", "-pu", "-t", pane, ROLE, ";", "set-option", "-pqu", "-t", pane, BY])
            .map(|_| window_looks(pane))
            .map_err(|e| format!("could not clear the name of {}: {e}", label(pane)));
    }
    if let Some(why) = refused(name) {
        return Err(format!("a pane name {why}: {name}"));
    }
    let failed = |why: String| format!("could not name {} {name}: {why}", label(pane));
    let _held = lock().map_err(failed)?;
    let names = data::pane_names().map_err(failed)?;
    if let Some(p) = beside(&names, pane).find(|p| same(&p.name) == same(name)) {
        return Err(format!("the name {} is taken by {}", p.name, label(&p.id)));
    }
    // the mark goes first: one left on a typed name would let the agent replace it
    let mut args = data::twice_q(pane, &[(BY, None)]);
    args.extend([";", "set-option", "-p", "-t", pane, ROLE, name]);
    data::tmux_write_said(&args)
        .map(|_| window_looks(pane))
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
    let names = data::pane_names()?;
    let held = names.iter().find(|p| p.id == pane).map_or("", |p| p.name.as_str());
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
        free(want, &beside(&names, &pane).map(|p| p.name.clone()).collect::<Vec<_>>())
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
    if named && name != held {
        window_looks(&pane); // the claude prints, but a panel in front of it may not
    }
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
