//! review-gate (#2112): the plugin that ends a Stop's turn on a concession or at the rewake cap,
//! hands a queued review over, and keeps the pane's ◆, `@cockpit_review`, at a Stop under
//! `sub-reconcile`, in that order and in one process, as scripts/review-gate's Stop and the ◆ did
//! in two. First the concession: a file `cockpit-tui concede` wrote under the pane's key in
//! `review/` ([`crate::hook::review`]) ends the turn with its line, as long as it is a plain file
//! younger than an hour ([`arm`], #52). Then the cap: a Stop that Claude Code sent back
//! (`stop_hook_active`) counts one more in `review/loop-<key>`, the turn ends at
//! `@cockpit_rewake_cap` ([`cap`], 10 by default, 0 off), and any other Stop drops the count. A
//! turn ended either way prints `{"continue":false}` with its reason on stdout and hands nothing
//! over, so a queued review stays for the Stop after the next prompt. Then the drain: a review
//! queued while the agent was busy waits in a tmux buffer, one tmux call takes a copy of it and
//! prints it, and a second deletes that copy, which claims it ([`drain`], #2817). Its text is the
//! Stop's `additionalContext` on stdout, which starts another turn, so the plugin plans running
//! for the pane and no ◆. A review whose buffer is gone is said lost, and
//! the ◆ runs. The drain is the one write a plugin makes itself ([`crate::hook::plugin::Plugin`]),
//! and an observed plugin or COCKPIT_READONLY makes none. Last the ◆: a Stop paused on a task that
//! holds the pane ([`subs::held`]) keeps the mark and its reason, and any other runs `tmux-review
//! --delta` on the pane, under [`BOUND`] ([`delta`]): 0 is a change to review, pending, 1 a clean
//! tree or one only other live sessions changed, no mark, and any other answer leaves the mark and
//! names why in `@cockpit_review_err` ([`of_exit`]). A changed mark is a pane write and
//! [`Req::Recount`], so the window's, the session's and the fleet's sums count it, whatever the
//! pane-state plugin plans: after its done, the recount repeats done's tail. The recount is a tmux
//! call of its own after the dispatch's first ([`crate::panestate::alone`]). A changed reason is
//! written, and a new one is said, the pane named by its label ([`named`]), as the verb's error
//! after the writes (#960, #1312, #1407). When the walk to the claude above the hook faults, the
//! Stop runs the concession and the cap alone (#1992). A read that tmux cut never gets here: the
//! dispatcher's one read fails on it ([`crate::data::options_and_reads`], #2414).
use crate::data::{NoLabel, TmuxError};
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plan::{Dir, Op};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::{review, subs};
use crate::panel::capture::{ErrOut, Unended, bounded, ended, unwaited};
use crate::panestate::Req;
use serde_json::json;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const STATE: &[Cap] = &[
    Cap::State(Scope::PaneOpts),
    Cap::State(Scope::FleetOpts),
    Cap::State(Scope::Board),
    Cap::State(Scope::Files(Dir::Review)),
];

static GRANTS: &[Grant] = &[Grant {
    event: Event::Stop,
    matcher: None,
    caps: STATE,
}];

/// The pane read: the pane's id, which a pane that is gone answers empty (#2336), the mark, its
/// reason, the queued review's buffer and what ran behind the turn.
const READ: &str = "#{pane_id}\u{1f}#{@cockpit_review}\u{1f}#{@cockpit_review_err}\u{1f}#{@cockpit_review_queued}\u{1f}#{@cockpit_behind}";

/// How long `tmux-review --delta` may take: 4 s, set under the 5 s Claude Code gave review-gate's
/// Stop entry (Q5 of #2112's S4 plan) and kept since that entry retired, as sub-reconcile's entry
/// sets no timeout (Q8 of PR 3's plan). Past it the child is killed with its group.
pub const BOUND: Duration = Duration::from_secs(4);

/// How long a concession ends the pane's next turn: an hour, as review-gate's `find -mmin -60`.
/// An older one is a killed agent's or a reused pane id's, and is removed unsaid (#52).
const CONCEDE_FOR: u64 = 3600;

/// The cap when `@cockpit_rewake_cap` is unset or no count ([`cap`]).
pub(crate) const CAP: u64 = 10;

/// The plugin, with no state of its own.
pub struct ReviewGate;

impl Plugin for ReviewGate {
    fn name(&self) -> &'static str {
        "review-gate"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn reads(&self, _event: Event) -> Option<&'static str> {
        Some(READ)
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let Body::Stop(e) = &ev.body else {
            return Ok(Effects::default());
        };
        let Some(pane) = cx.pane else {
            return Ok(Effects::default());
        };
        let files = cx.root.map(|r| Files::of(r, cx.tmux.unwrap_or_default(), pane));
        let armed = arm(files.as_ref(), e.stop_hook_active == Some(true), cx.now, cap(cx.rewake_cap));
        let Some(rest) = cx.said.and_then(|s| crate::data::pane_answer(pane, s)).filter(|_| !cx.faulted) else {
            return Ok(armed);
        };
        let read = Read::of(&rest);
        let name = std::cell::OnceCell::new();
        let label = || name.get_or_init(|| named(pane)).clone();
        let drained = armed.out.is_none().then(|| {
            let ask = |a: &[&str]| crate::data::tmux_owned(a);
            drain(
                pane,
                &read.queued,
                guard(cx.sets, crate::data::readonly()),
                std::process::id(),
                &ask,
            )
        });
        let fx = stop(
            pane,
            !subs::held(e, &read.behind, "", cx.now).record.is_empty(),
            &read,
            drained,
            &|r| delta(r, cx.tmux_review, pane),
            &label,
        );
        Ok(Effects {
            files: armed.files,
            out: armed.out.or(fx.out),
            ..fx
        })
    }
}

/// review-gate's files for a pane: `review/` in the hook's root, and the pane's key
/// ([`review::key`]), which names its rewake count and its concession.
struct Files {
    dir: PathBuf,
    key: String,
}

impl Files {
    fn of(root: &Path, tmux: &str, pane: &str) -> Files {
        Files {
            dir: root.join(Dir::Review.name()),
            key: review::key(tmux, pane),
        }
    }

    fn concede(&self) -> String {
        review::concede_name(&self.key)
    }

    fn count(&self) -> String {
        format!("loop-{}", self.key)
    }
}

/// The cap `said`, `@cockpit_rewake_cap`'s value, names: a count of 9 digits or fewer, where 0
/// turns the cap off, else [`CAP`], as review-gate read it: unset, a word, and 10 digits or more,
/// which once left the cap off in bash's `[ -gt ]`, all give 10 (#52).
fn cap(said: &str) -> u64 {
    count(said).unwrap_or(CAP)
}

/// `said` as a cap: a count of 9 digits or fewer.
pub(crate) fn count(said: &str) -> Option<u64> {
    let whole = said.len() < 10 && said.bytes().all(|b| b.is_ascii_digit());
    whole.then(|| said.parse().ok()).flatten()
}

/// The concession and the rewake cap of a Stop at unix second `now` (#52, #2112). With no state
/// folder, `files` none, there is neither. A concession that is a plain file, no link, younger
/// than [`CONCEDE_FOR`] ends the turn with its first line, control characters dropped, and an
/// older one is removed. Then a Stop Claude Code sent back, `active`, counts one more, and at
/// `cap`, when it is not 0, ends the turn. Any other Stop removes the count. A turn ended prints
/// `{"continue":false,"stopReason":...}` and removes both files.
fn arm(files: Option<&Files>, active: bool, now: u64, cap: u64) -> Effects {
    let mut fx = Effects::default();
    let Some(f) = files else {
        return fx;
    };
    let remove = |names: Vec<String>| Op::Remove { dir: Dir::Review, names };
    let end = |why: String| Effects {
        files: vec![remove(vec![f.count(), f.concede()])],
        out: Some(json!({"continue": false, "stopReason": format!("cockpit: {why}")})),
        ..Effects::default()
    };
    let at = f.dir.join(f.concede());
    if let Some(m) = std::fs::symlink_metadata(&at).ok().filter(|m| m.is_file()) {
        if now.saturating_sub(u64::try_from(m.mtime()).unwrap_or(0)) < CONCEDE_FOR {
            let why = first_line(&at);
            let why = if why.is_empty() { "no reason given".into() } else { why };
            return end(format!("the agent conceded the goal: {why}"));
        }
        fx.files.push(remove(vec![f.concede()]));
    }
    let count = f.dir.join(f.count());
    if active {
        let n = first_line(&count).parse::<u64>().unwrap_or(0).saturating_add(1);
        if cap > 0 && n >= cap {
            return end(format!(
                "{n} stop-hook rewakes in one turn ({} {cap}); /goal clear ends the goal, a new prompt resumes it",
                review::REWAKE_CAP
            ));
        }
        fx.files.push(Op::Replace {
            dir: Dir::Review,
            name: f.count(),
            text: n.to_string(),
        });
    } else if std::fs::symlink_metadata(&count).is_ok() {
        fx.files.push(remove(vec![f.count()]));
    }
    fx
}

/// The first line of the file at `path`, from its first 4 KiB, with its control characters
/// dropped. Empty when it cannot be read.
fn first_line(path: &Path) -> String {
    let mut b = Vec::new();
    let _ = std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut b));
    let text = String::from_utf8_lossy(&b);
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// Why the drain may make no call: the plugin is observed, `sets` false, so it writes nothing,
/// or COCKPIT_READONLY is set, `readonly`, as for every tmux write ([`crate::data::tmux_write`]).
fn guard(sets: bool, readonly: bool) -> Option<&'static str> {
    if !sets {
        Some("review-gate is observed")
    } else if readonly {
        Some("COCKPIT_READONLY is set")
    } else {
        None
    }
}

/// What the drain did with a queued review ([`drain`]).
#[derive(Debug, PartialEq)]
enum Drain {
    /// The option is empty: nothing is queued, and no call is made.
    Nothing,
    /// The review's text, taken out of tmux and claimed by the release: it is handed over.
    Handed(String),
    /// The take printed nothing: the option named another value by then, as a paste, another
    /// Stop's take or a session's end that took the review leaves, or a cut test, which keeps the
    /// option and the buffer for the next Stop (#2774). No other call is made.
    Taken,
    /// The buffer of that name is gone: the review is lost, and the option is unset.
    Lost(String),
    /// No call was made, as the plugin is observed or COCKPIT_READONLY is set: why. The option
    /// stays for a Stop that may write.
    Guarded(String),
    /// tmux did not answer the take: why. tmux never ran it, which leaves the option and the buffer
    /// as they were, or ran it late, which leaves both named the drain's copy: either way the next
    /// Stop takes the review (#2817). Or tmux cut each try of the take, which leaves the two as they
    /// were, or of the release, which leaves both named the drain's copy (#3446).
    Waits(String),
    /// tmux answered the take and not the release: why. The text is not handed over, as tmux may
    /// never run the release, which leaves the copy for the next Stop, or run it late, which
    /// deletes the copy (#2817).
    Unsure(String),
    /// The release's delete found no copy, in tmux's words, which start `unknown buffer`: another
    /// Stop's take or a session's end took the drain's copy (#2817).
    Claimed(String),
    /// A call could not reach tmux, tmux said no server runs ([`crate::data::no_server`]), or the
    /// release failed in any other words: why.
    Unreachable(String),
}

/// The drain of the review queued for `pane`, the option's value `value` as the dispatch's read saw
/// it, and the tmux calls it made (#2112, #2817). An empty value is [`Drain::Nothing`], and
/// `guard`, why no write may be made, is [`Drain::Guarded`], each with no call. A value that names
/// the pane's buffer or a drain's copy of it ([`review::queued_named`]) is the source, and the drain
/// takes it, then releases it, in two calls. Any other value never enters a command: it gets
/// [`foreign`]'s one call.
///
/// The take is an if-shell -F that compares the option with the source inside tmux, as a delivery
/// may queue or paste between the read and the call. The compare is whole only inside
/// `#{?...,1,0}`: a bare `#{==:...}` cut before its left side reads both sides empty and gives 1,
/// while tmux reads every expansion after a cut as empty (format.c, format_check_time) and the 1
/// is read last. It has no else arm, so a compare that reads false, cut or not, prints nothing
/// ([`Drain::Taken`]). Its arm sets the option to the drain's own
/// copy, the pane's buffer name, `-drain-` and `pid`, twice with -q ([`crate::data::twice_q`],
/// #2774), renames the source to the copy and shows it. tmux runs one client's commands in order
/// until one waits, and an if-shell -F runs its arm right after itself (tmux 3.8 cmd-queue.c
/// cmdq_next, cmd-if-shell.c), so the arm runs whole up to show-buffer, which waits for this
/// client to take the text (cmd-save-buffer.c). A queue arm landing in that wait renames its buffer
/// onto the pane's name, free again (paste.c paste_rename). The take deletes nothing, so a take
/// tmux runs after the hook killed its client past 2 s leaves the option and the buffer both
/// naming the copy, which the next Stop takes (#2817).
///
/// The release goes once the take printed text: delete-buffer of the copy, then [`unsets`]. The
/// delete is the claim: the text, its trailing newlines trimmed as bash's `$(...)` trims them, is
/// handed over only when tmux answered the release with exit 0, so a review is handed over once. A
/// failed delete ends the call before the unsets (cmd-queue.c, cmdq_remove_group). tmux's words
/// that start `unknown buffer` say another Stop or a session's end took the copy
/// ([`Drain::Claimed`]), and any other words are unreachable. A release tmux did not answer hands
/// nothing over ([`Drain::Unsure`]).
///
/// A take that fails in tmux's words says the source's buffer is gone, and the option may name the
/// copy by then, so the drain sends [`unsets`] alone, and the review is lost. A take tmux did not
/// answer waits for the next Stop, and so does a take or a release whose every try tmux cut
/// ([`TmuxError::Cut`]): a cut take leaves the option and its buffer as they were, and a cut release
/// leaves both named the copy. A call that cannot reach tmux or finds no server is unreachable.
fn drain(pane: &str, value: &str, guard: Option<&str>, pid: u32, ask: &dyn Fn(&[&str]) -> Result<String, TmuxError>) -> (Drain, u32) {
    if value.is_empty() {
        return (Drain::Nothing, 0);
    }
    if let Some(why) = guard {
        return (Drain::Guarded(why.into()), 0);
    }
    let Some(src) = review::queued_named(pane, value) else {
        return (foreign(pane, pid, ask), 1);
    };
    let mine = format!("{}-drain-{pid}", review::queued(pane));
    let test = format!("#{{?#{{==:#{{@cockpit_review_queued}},{src}}},1,0}}");
    let set = crate::data::twice_q(pane, &[("@cockpit_review_queued", Some(mine.as_str()))]).join(" ");
    let take = format!("{set} ; set-buffer -b {src} -n {mine} ; show-buffer -b {mine}");
    let text = match ask(&["if-shell", "-F", "-t", pane, &test, &take]) {
        Ok(out) if out.is_empty() => return (Drain::Taken, 1),
        Ok(out) => out,
        Err(e @ (TmuxError::NoAnswer | TmuxError::Cut(_))) => return (Drain::Waits(e.to_string()), 1),
        Err(TmuxError::Failed(said)) if !crate::data::no_server(&said) => {
            let _ = ask(&unsets(pane, &mine).iter().map(String::as_str).collect::<Vec<_>>());
            return (Drain::Lost(src), 2);
        }
        Err(e) => return (Drain::Unreachable(e.to_string()), 1),
    };
    let release = [
        vec!["delete-buffer".into(), "-b".into(), mine.clone(), ";".into()],
        unsets(pane, &mine),
    ]
    .concat();
    let d = match ask(&release.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(_) => Drain::Handed(text.trim_end_matches('\n').to_string()),
        Err(TmuxError::NoAnswer) => Drain::Unsure(TmuxError::NoAnswer.to_string()),
        Err(TmuxError::Cut(why)) => Drain::Waits(why),
        Err(TmuxError::Failed(said)) if said.starts_with("unknown buffer") => Drain::Claimed(said),
        Err(e) => Drain::Unreachable(e.to_string()),
    };
    (d, 2)
}

/// The option of `pane` unset twice, each copy in an if-shell -F that compares it with `mine`, the
/// drain's copy, so a newer review queued since keeps its option (#2817). The compare sits in
/// `#{?...,1,0}`, as the take's does ([`drain`]), so a cut reads false. tmux expands the test and
/// the option's name each as a format, and one call takes at most one cut (#2774), so one copy
/// lands.
fn unsets(pane: &str, mine: &str) -> Vec<String> {
    let test = format!("#{{?#{{==:#{{@cockpit_review_queued}},{mine}}},1,0}}");
    let unset = format!("set-option -pqu -t {pane} @cockpit_review_queued");
    let one: [&str; 6] = ["if-shell", "-F", "-t", pane, &test, &unset];
    one.iter().chain(&[";"]).chain(one.iter()).map(|s| s.to_string()).collect()
}

/// The drain's one call for a value that names neither the pane's buffer nor a drain's copy of it,
/// as a hand-set value does (#2112, #2774). An if-shell -F whose test reads 1 only when whole and
/// says the option still holds a value of neither shape runs an arm that prints a mark with the
/// option's value, then unsets it, so the value never enters the command. tmux reads every
/// expansion after a cut as empty (format.c, format_check_time), and the 1 is read last, so a cut
/// does nothing and the next Stop reads the option again. The mark then a value: the option named
/// another buffer, and the review is lost. Anything else: the option changed since the read, as a
/// delivery leaves it, and nothing is said.
fn foreign(pane: &str, pid: u32, ask: &dyn Fn(&[&str]) -> Result<String, TmuxError>) -> Drain {
    let own = review::queued(pane);
    let mark = format!("cockpit-drain-{pid}:");
    let test = format!("#{{?#{{m/r:^{own}(-drain-[0-9]+)?$,#{{@cockpit_review_queued}}}},0,#{{?#{{@cockpit_review_queued}},1,0}}}}");
    let arm = format!("display-message -p -t {pane} '{mark}#{{@cockpit_review_queued}}' ; set-option -pu -t {pane} @cockpit_review_queued");
    match ask(&["if-shell", "-F", "-t", pane, &test, &arm]) {
        Ok(out) => match out.trim_end_matches('\n').strip_prefix(&mark) {
            Some(name) => Drain::Lost(name.to_string()),
            None => Drain::Taken,
        },
        Err(e @ (TmuxError::NoAnswer | TmuxError::Cut(_))) => Drain::Waits(e.to_string()),
        Err(e) => Drain::Unreachable(e.to_string()),
    }
}

/// A Stop's work on `pane` after its concession and cap, from `read` and `drained`, the drain and
/// its calls, none when the turn ended. A review handed over is the Stop's `additionalContext` on
/// stdout and running for the pane, as it starts another turn, with no ◆. One lost is said. One
/// guarded, waiting, unsure, claimed or unreachable is said with nothing written, in one line each
/// (#2817). Else a `held` Stop keeps the mark and its reason, and any other takes them from `delta`
/// ([`plan`]), a lost line said before a new reason. `label` names the pane on a
/// line said.
fn stop(
    pane: &str,
    held: bool,
    read: &Read,
    drained: Option<(Drain, u32)>,
    delta: &dyn Fn(&str) -> (String, String),
    label: &dyn Fn() -> String,
) -> Effects {
    let (drained, calls) = drained.unwrap_or((Drain::Nothing, 0));
    let said = |line: String, why: &str| {
        crate::data::log(&format!("the review queued for {pane}: {why}"));
        Effects {
            say: Some(line),
            calls,
            ..Effects::default()
        }
    };
    // the review's folder, which `prefix + i` prints, keeps each batch delivered in delivered.md (#2817)
    let missing = || {
        format!(
            "{} didn't get your review. Send it yourself: prefix i there shows its folder",
            label()
        )
    };
    let unsure = || format!("look into {}: your review may be missing. prefix i there shows its folder", label());
    let lost = match drained {
        Drain::Handed(text) => {
            return Effects {
                out: Some(json!({"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": text}})),
                state: Some(Req::Running),
                // the person's words, with no prompt's hook (#3482)
                tmux: vec![super::unseen::persons(pane).split(' ').map(String::from).collect()],
                calls,
                ..Effects::default()
            };
        }
        Drain::Guarded(why) | Drain::Waits(why) => {
            return said(format!("your review waits until {}'s next turn ends: {why}", label()), &why);
        }
        Drain::Unsure(why) | Drain::Claimed(why) => return said(unsure(), &why),
        Drain::Unreachable(why) => return said(missing(), &why),
        Drain::Lost(name) => {
            crate::data::log(&format!("the review queued for {pane}: tmux holds no buffer {name}"));
            Some(missing())
        }
        Drain::Nothing | Drain::Taken => None,
    };
    let (want, err) = if held {
        (read.review.clone(), read.err.clone())
    } else {
        delta(&read.review)
    };
    let fx = plan(pane, read, &want, &err, label);
    // a lost review comes first: why the ◆ stays is in @cockpit_review_err too
    Effects {
        say: lost.or(fx.say),
        calls,
        ..fx
    }
}

/// How a line said names `pane`: its label ([`crate::data::label_of`]), or its id with why tmux
/// gave no label, so a failed read is said and not passed over (#1407, #2112).
fn named(pane: &str) -> String {
    named_by(pane, crate::data::label_of(pane))
}

/// [`named`]'s words for `pane` from the label read `got`.
fn named_by(pane: &str, got: Result<crate::data::Label, NoLabel>) -> String {
    match got {
        Ok(l) => l.spelled("·"),
        Err(NoLabel::Gone) => format!("{pane} (tmux has no such pane or did not answer)"),
        Err(NoLabel::ListUnread) => format!("{pane} (tmux did not answer the agent list)"),
    }
}

/// The plugin's read after the pane's id ([`READ`]): the mark, its reason and the queued review's
/// buffer, and `@cockpit_behind`.
#[derive(Debug, PartialEq)]
struct Read {
    review: String,
    err: String,
    queued: String,
    behind: String,
}

impl Read {
    fn of(rest: &str) -> Read {
        let f: Vec<&str> = rest.split('\u{1f}').collect();
        let at = |i: usize| f.get(i).copied().unwrap_or_default().to_string();
        Read {
            review: at(0),
            err: at(1),
            queued: at(2),
            behind: at(3),
        }
    }
}

/// What `tmux-review --delta` on `pane` says for the mark: the mark wanted and its reason, from
/// `review`, the mark now. `tool` is the tmux-review to run, none when COCKPIT_TMUX_REVIEW is not
/// set. One that cannot start answers as bash would for it, 127 when it is missing and 126 when it
/// cannot run, and one past [`BOUND`] is killed and named.
fn delta(review: &str, tool: Option<&Path>, pane: &str) -> (String, String) {
    let keep = |why: String| (review.to_string(), why);
    let Some(tool) = tool else {
        return keep("tmux-review cannot run: COCKPIT_TMUX_REVIEW is not set".into());
    };
    let mut c = Command::new(tool);
    c.args(["--delta", pane]);
    match bounded(c, ErrOut::Piped).map(|g| ended(g, Instant::now() + BOUND)) {
        Err(e) => of_exit(review, if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }, b""),
        Ok(Err(Unended::Late)) => keep(format!("tmux-review gave no answer in {} s", BOUND.as_secs())),
        Ok(Err(Unended::WaitFailed(e))) => keep(unwaited("tmux-review", &e)),
        Ok(Ok((st, _, err))) => of_exit(review, st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0)), &err),
    }
}

/// The mark and its reason for `--delta`'s exit `rc` and its stderr `err`, from `review`, the mark
/// now, by review-gate's table (#944, #959, #960, #1286, #2146): 0 pending, 1 none, and the rest keep
/// the mark: 2 the first line of what tmux-review said, as the words of a pane list it could not
/// read (#2718), and with none the diff cannot be read, 3 tmux-review cannot load, and any other
/// cannot run, with the exit, then that first line, as for 5 its refusal of the board.
fn of_exit(review: &str, rc: i32, err: &[u8]) -> (String, String) {
    let said = String::from_utf8_lossy(err);
    let line = crate::pick::spaced(said.lines().next().unwrap_or_default());
    let line = line.trim();
    let why = match rc {
        0 => return ("pending".into(), String::new()),
        1 => return (String::new(), String::new()),
        2 if line.is_empty() => "the diff cannot be read".into(),
        2 => line.to_string(),
        3 => "tmux-review cannot load".into(),
        _ if line.is_empty() => format!("tmux-review cannot run (exit {rc})"),
        _ => format!("tmux-review cannot run (exit {rc}): {line}"),
    };
    (review.to_string(), why)
}

/// The writes for the mark `want` and the reason `err` on `pane`, from `read`: the mark set or unset
/// when it changes, with [`Req::Recount`], and the reason when it changes, a new one said with the
/// pane's label, `label`, asked only then (#1407). The dispatcher puts these writes first in the
/// Stop's one call (`crate::panestate::send_with`), and tmux expands each set's option name as a
/// format, which a stall can cut to "". A plain set on a cut name failed and ended the call there:
/// done was never written and the recount skipped, so the pane read running while the agent waited
/// (#2774). So the mark goes twice with -q ([`crate::data::twice_q`]), and one copy lands, and the
/// reason once with -q, as a cut loses only that line, which the next Stop writes again. The -q also
/// hides a pane gone before the call, which the done state's mark still says.
fn plan(pane: &str, read: &Read, want: &str, err: &str, label: &dyn Fn() -> String) -> Effects {
    let opt = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<String>>();
    let mut fx = Effects::default();
    if read.review != want {
        let mark = if want.is_empty() {
            crate::data::twice_q(pane, &[("@cockpit_review", None)])
        } else {
            crate::data::twice_q(pane, &[("@cockpit_review", Some(want))])
        };
        fx.tmux.push(opt(&mark));
        fx.state = Some(Req::Recount);
    }
    if err != read.err {
        if err.is_empty() {
            fx.tmux.push(opt(&["set-option", "-pqu", "-t", pane, "@cockpit_review_err"]));
        } else {
            fx.tmux.push(opt(&[
                "set-option",
                "-pq",
                "-t",
                pane,
                "@cockpit_review_err",
                &crate::branch::semi_esc(err.to_string()),
            ]));
            fx.say = Some(format!("the ◆ of {} may be wrong: {err}", label()));
        }
    }
    fx
}
