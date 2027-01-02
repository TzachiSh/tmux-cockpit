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
//! as the name may be the user's. [`described`] is the one rule of its text. Both are needed, and
//! cockpit gives what the claude left out by the end of its first turn ([`Fill`], #3112). After the
//! description it takes PR and issue numbers ([`numbers`], #3439).
//!
//! Every write that depends on whose name or description a pane holds tests it in its own tmux call
//! ([`if_agents`], [`own`], [`restored`]), as a name can be typed between any read and the write.
use crate::data::numbers::{self, NUMBERS, Numbers};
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

/// The unix second the claude wrote its description or was last reminded of it (`msg::Reminder`).
pub(crate) const DESC_AT: &str = "@cockpit_desc_at";
/// The seconds after which a prompt reminds the claude of its description: 30 minutes.
pub(crate) const DESC_OLD: u64 = 30 * 60;

/// 1 beside a name or a description cockpit gave for a claude that gave none ([`Fill`], #3112). The claude's
/// own, or a name the user types, takes it off.
pub(crate) const ROLE_AUTO: &str = "@cockpit_role_auto";
pub(crate) const DESC_AUTO: &str = "@cockpit_desc_auto";

/// The session of the pane, by its id, and its title inside Claude Code as cockpit left it last (#3151), as
/// Claude Code does not say who gave a title. After the id comes the name cockpit gave ([`titled_as`]), or
/// for a title the user gave the sums of it and of the pane's name then ([`met`]).
pub(crate) const TITLED: &str = "@cockpit_titled";

/// [`TITLED`]'s value for the session `sid` that got `name` from cockpit.
pub(crate) fn titled_as(sid: &str, name: &str) -> String {
    format!("{sid} {name}")
}

/// What follows the id in [`TITLED`] for the user's `title`, met while the pane had `name`. Sums, so no
/// text of a title goes into a tmux command. No name starts with a `=`.
pub(crate) fn met(title: &str, name: &str) -> String {
    let sum = |t| crate::panel::prompts::fnv(t);
    format!("={:016x} {:016x}", sum(title), sum(name))
}

/// What [`TITLED`]'s value `titled` keeps of the title of the session `sid`, empty for none.
pub(crate) fn kept<'a>(titled: &'a str, sid: &str) -> &'a str {
    titled.strip_prefix(sid).and_then(|k| k.strip_prefix(' ')).unwrap_or_default()
}

/// Whose a session's title is ([`whose`]).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Whose {
    /// Cockpit gave it, as it is or as Claude Code changed it ([`variant`]).
    Cockpits,
    /// The user gave it, and a hook met it before.
    Met,
    /// Another one than the kept: the user gave it since.
    New,
    /// Nothing is kept of the session, so it may be new or old.
    Unknown,
}

/// The one answer to whose `title` is, by what is [`kept`] of its session (#3151).
///
/// | kept | title | whose |
/// |---|---|---|
/// | nothing | any | not known |
/// | the name `Builder` | `Builder` | cockpit's |
/// | the name `Builder` | `Builder-quiet-otter` | cockpit's |
/// | the sums of `login bug` ([`met`]) | `login bug` | the user's, met |
/// | either | any other | the user's, new |
///
/// A `/rename` to the pane's name and two more words in small letters reads as the second row: the
/// payload has no field that tells the two apart.
pub(crate) fn whose(title: &str, kept: &str) -> Whose {
    if kept.is_empty() {
        Whose::Unknown
    } else if title == kept || variant(title, kept) {
        Whose::Cockpits
    } else if met(title, "").split(' ').next() == kept.split(' ').next() {
        Whose::Met
    } else {
        Whose::New
    }
}

/// Whether `title` is what Claude Code makes of `name` when another live session on the machine has it:
/// "starting or renaming a session to a name another live session already uses gives it a `name-word-word`
/// variant and tells you" (its changelog, 2.1.232,
/// <https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md>). It does not say what a word is. The
/// ones Claude Code shows elsewhere, as in `mac-quiet-otter`, are of small letters
/// (<https://code.claude.com/docs/en/sessions>).
fn variant(title: &str, name: &str) -> bool {
    let words = title.strip_prefix(name).and_then(|t| t.strip_prefix('-'));
    let small = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase());
    words.and_then(|w| w.split_once('-')).is_some_and(|(a, b)| small(a) && small(b))
}

/// What an agent sets on its pane: each mark, and the options that go with the claude it names.
pub(crate) const OWNED: [(&str, &[&str]); 2] = [
    (BY, &[ROLE, ROLE_AUTO]),
    (DESC_BY, &[DESC, DESC_BRANCH, DESC_AT, DESC_AUTO, NUMBERS]),
];

/// [`BY`] or [`DESC_BY`] of what an agent set, whose claude is about to be resumed in the pane, by a restart
/// (`fleet::gated_launch`) or a layout restore: the claude that resumes takes it over
/// (`hook::session::calls`), and the end of the one before does not match it.
pub(crate) const KEPT: &str = "kept";

/// The longest name a user can type, and the longest an agent can give.
pub(crate) const MAX: usize = 32;
pub(crate) const OWN_MAX: usize = 16;

/// The longest description a claude can give ([`given`]) or cockpit makes, in terminal columns.
pub(crate) const DESC_MAX: usize = 45;
/// The most characters of one, wherever it comes from, as a mark can take no column of its own.
const DESC_CHARS: usize = 120;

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
/// nothing is left, or when it has over [`DESC_CHARS`], which is not cut.
pub(crate) fn described(text: &str) -> Result<String, String> {
    let line = plain(text);
    if !line.contains(char::is_alphanumeric) {
        return Err("a description is plain words, and this one has none".into());
    }
    let chars = line.chars().count();
    if chars > DESC_CHARS {
        return Err(format!("a description is up to {DESC_CHARS} characters, and this one is {chars}"));
    }
    Ok(line)
}

/// [`described`] for a text a claude gives now, which has up to [`DESC_MAX`] columns. A saved one can be longer.
fn given(text: &str) -> Result<String, String> {
    match described(text)? {
        d if d.width() > DESC_MAX => Err(format!("a description is up to {DESC_MAX} columns, and this one is {}", d.width())),
        d => Ok(d),
    }
}

/// The characters and the spaces of `text` that a description keeps, of any length.
fn plain(text: &str) -> String {
    let kept: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| c.is_alphanumeric() || is_mark(*c) || " .,:-_/()+&?!'".contains(*c))
        .collect();
    kept.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A description in the quotes tmux takes off a body's text: [`described`] leaves nothing that ends them.
fn quoted(desc: &str) -> String {
    format!("\"{desc}\"")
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
    data::fleet::branch_at(dir).map(|b| mark(&b))
}

/// The sum of `text` that stands in a pane option in its place.
pub(crate) fn mark(text: &str) -> String {
    format!("{:016x}", crate::panel::prompts::fnv(text))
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

/// The same of its saved description, by [`described`], and of the numbers the claude named with it.
pub(crate) fn restored_desc(pane: &str, desc: &str, numbers: Option<&Numbers>) -> Result<(), WriteError> {
    put_back(pane, DESC, desc, Some(DESC_BY))?;
    numbers.map_or(Ok(()), |n| put_back(pane, NUMBERS, &n.value(), None))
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
        let mut args = vec!["set-option", "-pu", "-t", pane, ROLE, ";"];
        args.extend(data::twice_q(pane, &[(BY, None), (ROLE_AUTO, None)]));
        return data::tmux_write_said(&args)
            .map(|_| window_looks(pane))
            .map_err(|e| format!("the name stays: {e}. Try again"));
    }
    if refused(name).is_some() {
        return Err(format!(
            "not renamed. Use up to {MAX} letters, digits, - _ or /, and start with a letter or digit"
        ));
    }
    let failed = |why: String| format!("not renamed to {name}: {why}. Try again");
    let _held = lock().map_err(failed)?;
    let names = data::pane_names().map_err(failed)?;
    if let Some(p) = beside(&names, pane).find(|p| same(&p.name) == same(name)) {
        return Err(format!("not renamed, {} is another pane's name. Choose another", p.name));
    }
    // the mark goes first: one left on a typed name would let the agent replace it
    let mut args = data::twice_q(pane, &[(BY, None), (ROLE_AUTO, None)]);
    args.extend([";", "set-option", "-p", "-t", pane, ROLE, name]);
    data::tmux_write_said(&args)
        .map(|_| window_looks(pane))
        .map_err(|e| failed(e.to_string()))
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
/// description `desc` with the numbers `nums`, and says the name it got ([`free`]), then the description as it is stored,
/// then the numbers. A
/// name the user set stays: the claude hands it back to set the description alone. Only the pane's own
/// claude may, the one its hooks named: no nested one, no `claude -p` ([`prints`]). A subagent runs its
/// commands in the same claude with the same environment, so it cannot be told apart here. The write
/// goes only while tmux still reads the same claude and the name it found, or one an agent set.
fn own(want: &str, desc: &str, nums: &[String]) -> Result<String, String> {
    let nums = numbers::given(nums)?;
    let desc = given(desc)?;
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
        "#{{pane_id}}\u{1f}#{{pane_pid}}\u{1f}#{{pid}}\u{1f}#{{@cockpit_claude_pid}}\u{1f}#{{{BY}}}\u{1f}#{{E:@cockpit_own}}\u{1f}#{{@cockpit_cwd}}\u{1f}#{{@cockpit_session}}\u{1f}#{{@cockpit_dir}}"
    );
    let said = data::tmux_said(&["display-message", "-p", "-t", &pane, &read]).map_err(|e| e.to_string())?;
    let said = data::pane_answer(&pane, &said).ok_or_else(unread)?;
    let [shell, server, claude, by, cockpits, cwd, session, dir] = said.split('\u{1f}').collect::<Vec<_>>()[..] else {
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
            "the user named this pane {held}, so it keeps that name: give it with the description"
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
    let folder = data::workdir::choose(&data::workdir::Candidates::from_options(dir, cwd)).dir;
    let branch = branch_mark(&folder);
    if !nums.is_empty() && !crate::board::is_session_id(session) {
        return Err(format!(
            "cockpit's hooks did not name the session of {pane}, so its numbers can't be kept"
        ));
    }
    let origin = if nums.is_empty() {
        None
    } else {
        crate::panel::changes::origin(&folder)
    };
    let nums = Numbers::new(session, origin.as_deref(), nums);
    let kept = nums.as_ref().map(|n| quoted(&n.value()));
    let text = quoted(&desc);
    let at = data::sessions::now().to_string();
    let mut sets = vec![
        (DESC_BY, Some(me.as_str())),
        (DESC, Some(text.as_str())),
        (DESC_BRANCH, branch.as_deref()),
        (DESC_AT, Some(at.as_str())),
        (DESC_AUTO, None),
        (ROLE_AUTO, None),
        (NUMBERS, kept.as_deref()),
    ];
    if name != held {
        // the mark first: a name without it would be the user's
        sets.splice(0..0, [(BY, Some(me.as_str())), (ROLE, Some(name.as_str()))]);
    }
    let role = if users {
        "1".into()
    } else {
        format!("#{{||:#{{==:#{{{ROLE}}},}},#{{{BY}}}}}")
    };
    let mut when = format!("#{{&&:#{{==:#{{@cockpit_claude_pid}},{me}}},{role}}}");
    if nums.is_some() {
        when = format!("#{{&&:#{{==:#{{@cockpit_session}},{session}}},{when}}}");
    }
    let body = format!(
        "{} ; display-message -p -t {pane} '#{{{ROLE}}}' ; display-message -p -t {pane} '#{{{DESC}}}' ; display-message -p -t {pane} '#{{{NUMBERS}}}'",
        data::twice_q(&pane, &sets).join(" ")
    );
    let got = data::tmux_write_said(&["if-shell", "-F", "-t", &pane, &when, &body]).map_err(|e| e.to_string())?;
    let mut got = got.lines();
    let named = got.next() == Some(name.as_str());
    if named && name != held {
        window_looks(&pane); // the claude prints, but a panel in front of it may not
    }
    let value = nums.as_ref().map(Numbers::value).unwrap_or_default();
    if named && got.next() == Some(desc.as_str()) && got.next().unwrap_or_default() == value {
        let words = nums.map(|n| format!("\n{}", n.words())).unwrap_or_default();
        Ok(format!("{name}\n{desc}{words}"))
    } else {
        Err(format!("{pane} changed meanwhile, so it was not named: run it again"))
    }
}

/// What cockpit gives a pane whose claude gave it no name or no description by the end of a turn
/// (#3112), each as it is to be stored, with [`ROLE_AUTO`] and [`DESC_AUTO`] beside it.
#[derive(Debug, PartialEq)]
pub struct Fill {
    /// The pane's claude, as [`BY`] names it
    me: String,
    name: Option<String>,
    desc: Option<String>,
}

/// The words a name leaves out, as they say nothing of the work.
const SMALL: [&str; 10] = ["a", "an", "the", "of", "for", "to", "and", "in", "on", "with"];

impl Fill {
    /// What the pane of the claude `me` needs, by the session's `title` and its folder `dir`. `named` when it
    /// has a name. `desc` is its description: none, one cockpit gave, which a title may replace, as it comes
    /// late and can change, or one that stays. The name stays once given, as others write to it.
    /// None when nothing is missing.
    pub fn of(me: &str, title: &str, dir: &str, named: bool, desc: Desc) -> Option<Fill> {
        let titled = titled(title);
        let name = (!named).then(|| {
            let folder = std::path::Path::new(dir).file_name().unwrap_or_default().to_string_lossy();
            let words = titled.as_deref().and_then(camel).or_else(|| camel(&folder));
            words.unwrap_or_else(|| "Claude".into())
        });
        let desc = match desc {
            Desc::None => Some(titled.unwrap_or_else(|| placed(dir))),
            Desc::Cockpits(held) => titled.filter(|t| *t != held),
            Desc::Given => None,
        };
        (name.is_some() || desc.is_some()).then(|| Fill { me: me.into(), name, desc })
    }

    /// The tmux calls [`Fill::write`] makes: one, and for a name the lock's, the names' two and the window's.
    pub(crate) fn calls(&self) -> u32 {
        if self.name.is_some() { 5 } else { 1 }
    }

    /// Writes it on `pane`, each value only while the same claude is the pane's and the value is still
    /// missing or cockpit's own, read in the write's own call: the user or the claude can have given one meanwhile.
    pub(crate) fn write(&self, pane: &str) -> Result<(), String> {
        let why = |e: String| format!("the pane got no name or description from cockpit: {e}");
        let me = self.me.as_str();
        let still = |free: &str| format!("#{{&&:#{{==:{CLAUDE_NOW},{me}}},{free}}}");
        let mut args: Vec<String> = Vec::new();
        let mut put = |when: String, sets: &[(&str, Option<&str>)]| {
            let sep = (!args.is_empty()).then(|| ";".to_string());
            let body = data::twice_q(pane, sets).join(" ");
            args.extend(sep);
            args.extend(["if-shell", "-F", "-t", pane, &when, &body].map(String::from));
        };
        if let Some(d) = &self.desc {
            let free = format!("#{{||:#{{==:#{{{DESC}}},}},#{{&&:#{{{DESC_AUTO}}},#{{==:#{{{DESC_BY}}},{me}}}}}}}");
            put(
                still(&free),
                &[
                    (DESC_BY, Some(me)),
                    (DESC_AUTO, Some("1")),
                    (DESC, Some(&quoted(d))),
                    (DESC_BRANCH, None),
                    (DESC_AT, None),
                ],
            );
        }
        let _held = self.name.as_ref().map(|_| lock()).transpose().map_err(why)?;
        if let Some(want) = &self.name {
            let names = data::pane_names().map_err(why)?;
            let name = free(want, &beside(&names, pane).map(|p| p.name.clone()).collect::<Vec<_>>());
            put(
                still(&format!("#{{==:#{{{ROLE}}},}}")),
                &[(BY, Some(me)), (ROLE_AUTO, Some("1")), (ROLE, Some(&name))],
            );
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        data::tmux_write_said(&args).map_err(|e| why(e.to_string()))?;
        if self.name.is_some() {
            window_looks(pane);
        }
        Ok(())
    }
}

/// What a hook does about the title of the pane's session inside Claude Code (#3151).
#[derive(Debug, PartialEq, Eq)]
pub struct Retitle {
    sid: String,
    /// What follows the id in [`TITLED`] once it is done.
    after: String,
    act: Act,
}

#[derive(Debug, PartialEq, Eq)]
enum Act {
    Keep,
    /// The session gets this name.
    Give(String),
    /// The pane, now called `held`, gets the user's `title` as its name.
    Take {
        title: String,
        held: String,
    },
    /// The pane, which has no name, gets back the one cockpit gave the session, as an agent's.
    Back(String),
    /// It did not get it, and the user is told why.
    Say(String),
}

impl Retitle {
    fn new(sid: &str, after: String, act: Act) -> Retitle {
        Retitle {
            sid: sid.into(),
            after,
            act,
        }
    }

    pub(crate) fn keep(sid: &str, after: String) -> Retitle {
        Retitle::new(sid, after, Act::Keep)
    }

    /// None for a name set by hand that breaks the rule ([`refused`]).
    pub(crate) fn give(sid: &str, name: &str) -> Option<Retitle> {
        refused(name)
            .is_none()
            .then(|| Retitle::new(sid, name.into(), Act::Give(name.into())))
    }

    pub(crate) fn take(sid: &str, title: &str, held: &str) -> Retitle {
        let (title, held) = (title.to_string(), held.to_string());
        Retitle::new(sid, met(&title, &held), Act::Take { title, held })
    }

    pub(crate) fn back(sid: &str, name: &str) -> Retitle {
        Retitle::new(sid, name.into(), Act::Back(name.into()))
    }

    /// Names `pane` by the session's title, before the hook's line: the user's as if typed there ([`typed`]),
    /// the one from cockpit as a restore does ([`restored`]).
    pub(crate) fn settle(&mut self, pane: &str) {
        let (title, held) = match &self.act {
            Act::Take { title, held } => (title, held),
            Act::Back(name) => {
                self.act = match restored(pane, name, true) {
                    Ok(()) => Act::Keep,
                    Err(why) => Act::Say(format!("cockpit: the pane did not get its name {name} back: {why}")),
                };
                return;
            }
            _ => return,
        };
        let name = joined(title);
        // an empty name would clear the pane's
        let got = if name.is_empty() {
            Err("the title has no character to name a pane by".into())
        } else {
            typed(pane, &name)
        };
        match got {
            Ok(()) => (self.after, self.act) = (met(title, &name), Act::Keep),
            Err(why) if held.is_empty() => self.act = Act::Say(format!("cockpit: the pane got no name from /rename: {why}")),
            Err(why) => self.act = Act::Say(format!("cockpit: the pane is still called {held} in tmux: {why}")),
        }
    }

    /// Adds what the hook says to `line`, its one line for `event`, or makes that line.
    pub(crate) fn add(&self, line: Option<serde_json::Value>, event: &str) -> Option<serde_json::Value> {
        let new = || serde_json::json!({"hookSpecificOutput": {"hookEventName": event}});
        match &self.act {
            Act::Give(name) => {
                let mut line = line.unwrap_or_else(new);
                line["hookSpecificOutput"]["sessionTitle"] = name.as_str().into();
                Some(line)
            }
            Act::Say(why) => {
                let mut line = line.unwrap_or_else(new);
                line["systemMessage"] = why.as_str().into();
                Some(line)
            }
            Act::Keep | Act::Take { .. } | Act::Back(_) => line,
        }
    }

    /// The tmux calls it makes: the record's, and for a pane it names the lock's, the names' two, the
    /// name's and the window's.
    pub(crate) fn calls(&self) -> u32 {
        if matches!(self.act, Act::Take { .. } | Act::Back(_)) {
            6
        } else {
            1
        }
    }

    /// Keeps on `pane` what the session's title is now, once the hook's line is out.
    pub(crate) fn told(&self, pane: &str) -> Result<(), String> {
        data::tmux_write_said(&data::twice_q(pane, &[(TITLED, Some(&titled_as(&self.sid, &self.after)))]))
            .map(drop)
            .map_err(|e| format!("cockpit will not know whose the session's title is: {e}"))
    }
}

/// `title` as the name of a pane: its words, each from a capital letter, with no space, so `login bug` is
/// `LoginBug`. One word stays as it is, and so does any character a name can't have.
pub(crate) fn joined(title: &str) -> String {
    let plain: String = title
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    match plain.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>()[..] {
        [one] => one.into(),
        ref words => words
            .iter()
            .flat_map(|w| w.chars().take(1).map(|c| c.to_ascii_uppercase()).chain(w.chars().skip(1)))
            .collect(),
    }
}

/// The description a pane has, as [`Fill::of`] asks.
#[derive(Debug, PartialEq)]
pub enum Desc {
    None,
    Cockpits(String),
    Given,
}

/// A session's title as a description, cut at a word. None for one with no word in it, and for one
/// that holds a secret: the rest of it may tell what the secret is of.
fn titled(title: &str) -> Option<String> {
    let (_, secrets) = crate::panel::redact::redact_clean(title);
    if secrets > 0 {
        return None;
    }
    cut(&plain(title))
}

/// The folder `dir` and its branch as a description: "shop on main".
fn placed(dir: &str) -> String {
    let folder = std::path::Path::new(dir).file_name().unwrap_or_default().to_string_lossy();
    let on = data::fleet::branch_at(dir).map(|b| format!(" on {b}")).unwrap_or_default();
    let (text, _) = crate::panel::redact::redact_clean(&format!("{folder}{on}"));
    cut(&plain(&text)).unwrap_or_else(|| "Claude Code".into())
}

/// `line`, one [`plain`] gave, cut to a description's length at its last whole word, or inside the first.
fn cut(line: &str) -> Option<String> {
    let fits = |s: &str| s.width() <= DESC_MAX && s.chars().count() <= DESC_CHARS;
    let mut got = String::new();
    for word in line.split(' ') {
        let more = if got.is_empty() {
            word.to_string()
        } else {
            format!("{got} {word}")
        };
        if !fits(&more) {
            break;
        }
        got = more;
    }
    if got.is_empty() {
        for c in line.graphemes(true) {
            if !fits(&format!("{got}{c}")) {
                break;
            }
            got.push_str(c);
        }
    }
    described(&got).ok()
}

/// `text` as a name an agent can give: its first words in CamelCase, whole ones that fit in [`OWN_MAX`], from
/// one that starts with a letter. Without [`SMALL`] words and any with a letter tmux would not
/// take in a name. None when no word is left.
fn camel(text: &str) -> Option<String> {
    let mut name = String::new();
    let words = text.split(|c: char| !c.is_alphanumeric() && !is_mark(c));
    for w in words.filter(|w| !w.is_empty() && w.is_ascii() && !SMALL.contains(&w.to_ascii_lowercase().as_str())) {
        if name.is_empty() && !w.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let w = if name.is_empty() { &w[..w.len().min(OWN_MAX)] } else { w };
        if name.len() + w.len() > OWN_MAX {
            break;
        }
        name.push_str(&w[..1].to_ascii_uppercase());
        name.push_str(&w[1..]);
    }
    (!name.is_empty()).then_some(name)
}

/// What a session is told of its pane's name (`msg::start_note`, `msg::Reminder`).
#[derive(Debug, PartialEq, Eq)]
pub enum Named {
    No,
    /// One cockpit gave ([`ROLE_AUTO`]), for its claude to replace
    Cockpits,
    Agent(String),
    User(String),
}

impl Named {
    /// The start note's words on the pane's name. They ask for no command, as a start does not say whether
    /// Claude Code would stop and ask the user for it (#3404).
    /// The user's name is data: it goes in with no backtick and no quote. `desc` is the pane's description, by
    /// [`described`], and `beside` what [`beside_words`] says. None while the claude gave no name: the
    /// pane has cockpit's, from the session's title, and no claude is asked for one (#3230).
    pub(crate) fn words(&self, desc: Option<&str>, beside: &str) -> Option<String> {
        let mut words = match self {
            Named::No | Named::Cockpits => return None,
            Named::Agent(n) => format!("This pane is named {n}.{beside}"),
            Named::User(n) => {
                let shown = crate::pick::clean(n).replace(['`', '"'], "");
                format!("The user named this pane \"{shown}\". Leave the name as it is.{beside}")
            }
        };
        if let Some(d) = desc {
            words.push_str(&format!(" Its description now is \"{d}\"."));
        }
        Some(words)
    }

    /// How the claude sets the name and the description, `cmd` the launcher as one shell word. A path that needs no
    /// quotes goes in without them, as a permission rule names it (docs/pickers-and-menus.md). With no name of
    /// its own, or one a hand set that a shell could read, `<Name>` stands for it.
    fn how(&self, cmd: &str) -> String {
        let n = match self {
            Named::Agent(n) | Named::User(n) if refused(n).is_none() => n.as_str(),
            _ => "<Name>",
        };
        format!(
            "run `{} name {n} \"<what you do now>\"`, one plain sentence of up to {DESC_MAX} characters",
            word(cmd)
        )
    }

    /// The line of a prompt that reminds the claude of its description `desc`, as the branch changed with `moved`
    /// ([`DESC_BRANCH`]), else as it is old ([`DESC_OLD`]). It names no branch, as a branch's name is not cockpit's text.
    pub(crate) fn remind(&self, cmd: &str, desc: &str, moved: bool) -> String {
        let why = if moved {
            "the branch has changed since this pane's description was written"
        } else {
            "check this pane's description"
        };
        let keep = if matches!(self, Named::Agent(_) | Named::User(_)) {
            " Keep the name."
        } else {
            ""
        };
        format!(
            "Cockpit: {why}: \"{desc}\". If it no longer says what you do, {}.{keep}",
            self.how(cmd)
        )
    }
}

/// What the reminder says of numbers (#3439): that they are optional, and which ones the claude named. Six real sessions got
/// these words. In digits, as a shell takes `#57` for a comment.
pub(crate) fn numbers_words(numbers: Option<&Numbers>) -> String {
    let (now, without) = numbers.map_or((String::new(), ""), |n| (format!(", now {}", n.words()), " Without them, none."));
    format!(" Optional, in digits after the closing quote: PR or issue numbers you already know{now}.{without} Look none up.")
}

/// What the start note says of the panes beside `pane`, named `name` (#3110): that another one of its project
/// has the name.
pub(crate) fn beside_words(pane: &str, name: &str) -> Result<String, String> {
    let names = data::pane_names()?;
    let taken = beside(&names, pane).any(|p| same(&p.name) == same(name));
    Ok(if taken {
        " Another pane of this project has that name too, so a message to it is refused.".into()
    } else {
        String::new()
    })
}

/// `cmd`, a launcher as one shell word, with no quotes when its path needs none.
fn word(cmd: &str) -> &str {
    let bare = cmd.trim_matches('\'');
    let plain = bare.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
    if plain { bare } else { cmd }
}

/// `cockpit-tui name %N <name>`: 0 once it is set, or cleared for an empty name. 1 with the line
/// for the client on stdout when it is not, and 2 for a usage error. `cockpit-tui name --own <Name>
/// <description> [<number>...]`: 0 with the name the pane got on stdout, the description on a second line and the numbers on a third, 1 with why
/// nothing was set on stderr.
pub fn main(args: &[String]) -> i32 {
    let (pane, name) = match args {
        [own_pane, ..] if own_pane == "--own" => {
            let [_, name, desc, nums @ ..] = args else {
                crate::out::err_line("cockpit-tui: name --own needs a name and a description: <Name> \"<what you do now>\"");
                return 2;
            };
            return match own(name, desc, nums) {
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
        [pane, name] => (pane, name),
        _ => return usage(),
    };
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
    crate::out::err_line("cockpit-tui: name needs one pane id like %3, then the name, or --own, a name and a description");
    2
}
