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
//! queued while the agent was busy waits in a tmux buffer, and one tmux call takes it and prints it
//! ([`drain`]). Its text is the Stop's `additionalContext` on stdout, which starts another turn, so
//! the plugin plans running for the pane and no ◆. A review whose buffer is gone is said lost, and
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
/// reason and the queued review's buffer.
const READ: &str = "#{pane_id}\u{1f}#{@cockpit_review}\u{1f}#{@cockpit_review_err}\u{1f}#{@cockpit_review_queued}";

/// How long `tmux-review --delta` may take: 4 s, set under the 5 s Claude Code gave review-gate's
/// Stop entry (Q5 of #2112's S4 plan) and kept since that entry retired, as sub-reconcile's entry
/// sets no timeout (Q8 of PR 3's plan). Past it the child is killed with its group.
pub const BOUND: Duration = Duration::from_secs(4);

/// How long a concession ends the pane's next turn: an hour, as review-gate's `find -mmin -60`.
/// An older one is a killed agent's or a reused pane id's, and is removed unsaid (#52).
const CONCEDE_FOR: u64 = 3600;

/// The cap when `@cockpit_rewake_cap` is unset or no count ([`cap`]).
const CAP: u64 = 10;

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
            let ask = |a: &[&str]| crate::data::tmux_said(a);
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
            subs::held(e).held > 0,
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
    if said.len() >= 10 || !said.bytes().all(|b| b.is_ascii_digit()) {
        return CAP;
    }
    said.parse().unwrap_or(CAP)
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
    /// The review's text, taken out of tmux: it is handed over.
    Handed(String),
    /// The call printed nothing: no option was left by it, as a paste that took the review
    /// leaves, or a cut test ran the else arm, which then does nothing, and the option and the
    /// buffer stay for the next Stop (#2774).
    Taken,
    /// The buffer of that name is gone: the review is lost, and the option is unset.
    Lost(String),
    /// No call was made, or tmux did not answer it: why. The option stays for the next Stop.
    Unchecked(String),
}

/// The drain of the review queued for `pane`, the option's value `value` as the dispatch's read saw
/// it, and the tmux calls it made. An empty one is [`Drain::Nothing`], and `guard`, why no write
/// may be made, is [`Drain::Unchecked`], each with no call. Else one call, `ask`, decides inside
/// tmux, as a delivery may queue or paste between two calls (#2112). tmux runs one client's
/// commands in order until one waits, and an if-shell -F runs its arm right after itself (tmux 3.8
/// cmd-queue.c cmdq_next, cmd-if-shell.c). show-buffer does wait, for this client to take the text
/// (cmd-save-buffer.c), and other clients run meanwhile. So the arm tests the option, unsets it and
/// renames the buffer to a name of this drain's own, from `pid`, before that wait: a queue arm
/// landing in it renames its buffer onto the pane's name, which is free again (paste.c
/// paste_rename), and the drain's show and delete touch only its own copy. The option's value never
/// enters the command: tmux compares it with the pane's name ([`review::queued`]). Its answer: the
/// text, trailing newlines trimmed as bash's `$(...)` trims them, is handed over. Nothing: no
/// option by then, as a paste that took the review leaves, or a cut, which keeps the option and
/// the buffer for the next Stop. A failed exit: the pane's buffer is gone. The mark then another
/// value: the option named another buffer, a hand-set value, and is unset. A call tmux did not
/// answer or could not run is unchecked. The take arm unsets the option twice with -q (#2774):
/// tmux expands its name as a format, and a plain unset on a cut name failed and dropped the rename
/// and the show, so the drain said the review was lost with its option and buffer both still there.
/// One -q alone would let the rename go on with the option still set.
/// The else arm acts only on a test that reads 1 only when whole and says the option holds another
/// value (#2774): a cut test read empty, tmux ran the else arm, and its bare test of the option
/// printed the mark and unset it, so the drain said the review was lost with its buffer still
/// there. A cut now does nothing, and the next Stop drains. tmux reads every expansion after a cut
/// as empty (format.c, format_check_time), and the 1 is read last, so any cut drops it.
fn drain(pane: &str, value: &str, guard: Option<&str>, pid: u32, ask: &dyn Fn(&[&str]) -> Result<String, TmuxError>) -> (Drain, u32) {
    if value.is_empty() {
        return (Drain::Nothing, 0);
    }
    if let Some(why) = guard {
        return (Drain::Unchecked(why.into()), 0);
    }
    let own = review::queued(pane);
    let (mine, mark) = (format!("{own}-drain-{pid}"), format!("cockpit-drain-{pid}:"));
    let test = format!("#{{==:#{{@cockpit_review_queued}},{own}}}");
    let unset = crate::data::twice_q(pane, &[("@cockpit_review_queued", None)]).join(" ");
    let take = format!("{unset} ; set-buffer -b {own} -n {mine} ; show-buffer -b {mine} ; delete-buffer -b {mine}");
    let other = format!(
        "if-shell -F -t {pane} '#{{?#{{&&:#{{@cockpit_review_queued}},#{{!=:#{{@cockpit_review_queued}},{own}}}}},1,0}}' \
         {{ display-message -p -t {pane} '{mark}#{{@cockpit_review_queued}}' ; set-option -pu -t {pane} \
         @cockpit_review_queued }}"
    );
    let d = match ask(&["if-shell", "-F", "-t", pane, &test, &take, &other]) {
        Err(TmuxError::Failed(_)) => Drain::Lost(own),
        Err(e) => Drain::Unchecked(e.to_string()),
        Ok(out) => {
            let out = out.trim_end_matches('\n');
            match out.strip_prefix(&mark) {
                Some(name) => Drain::Lost(name.to_string()),
                None if out.is_empty() => Drain::Taken,
                None => Drain::Handed(out.to_string()),
            }
        }
    };
    (d, 1)
}

/// A Stop's work on `pane` after its concession and cap, from `read` and `drained`, the drain and
/// its calls, none when the turn ended. A review handed over is the Stop's `additionalContext` on
/// stdout and running for the pane, as it starts another turn, with no ◆. One lost is said, and
/// one unchecked is said with nothing written. Else a `held` Stop keeps the mark and its reason,
/// and any other takes them from `delta` ([`plan`]), a lost line and a new reason said in one,
/// joined by "; ". `label` names the pane on a line said.
fn stop(
    pane: &str,
    held: bool,
    read: &Read,
    drained: Option<(Drain, u32)>,
    delta: &dyn Fn(&str) -> (String, String),
    label: &dyn Fn() -> String,
) -> Effects {
    let (drained, calls) = drained.unwrap_or((Drain::Nothing, 0));
    let lost = match drained {
        Drain::Handed(text) => {
            return Effects {
                out: Some(json!({"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": text}})),
                state: Some(Req::Running),
                calls,
                ..Effects::default()
            };
        }
        Drain::Unchecked(why) => {
            return Effects {
                say: Some(format!("the review queued for {} cannot be handed over: {why}", label())),
                calls,
                ..Effects::default()
            };
        }
        Drain::Lost(name) => Some(format!(
            "the review queued for {} is lost: tmux holds no buffer {name} for this pane",
            label()
        )),
        Drain::Nothing | Drain::Taken => None,
    };
    let (want, err) = if held {
        (read.review.clone(), read.err.clone())
    } else {
        delta(&read.review)
    };
    let fx = plan(pane, read, &want, &err, label);
    let say = [lost, fx.say].into_iter().flatten().reduce(|a, b| format!("{a}; {b}"));
    Effects { say, calls, ..fx }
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
/// buffer.
#[derive(Debug, PartialEq)]
struct Read {
    review: String,
    err: String,
    queued: String,
}

impl Read {
    fn of(rest: &str) -> Read {
        let f: Vec<&str> = rest.split('\u{1f}').collect();
        let at = |i: usize| f.get(i).copied().unwrap_or_default().to_string();
        Read {
            review: at(0),
            err: at(1),
            queued: at(2),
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
    let line: String = said
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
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
            fx.say = Some(format!("the ◆ of {} cannot be updated: {err}", label()));
        }
    }
    fx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};

    // the tests' write of a fake to exec (#2698)
    mod exec {
        include!("../../../tests/fake/exec.rs");
    }

    fn read(review: &str, err: &str, queued: &str) -> Read {
        Read::of(&format!("{review}\u{1f}{err}\u{1f}{queued}"))
    }

    /// The mark's write of pending on %5: its set twice with -q (#2774).
    const PENDING: &str = "set-option -pq -t %5 @cockpit_review pending ; set-option -pq -t %5 @cockpit_review pending";

    fn calls(fx: &Effects) -> Vec<String> {
        fx.tmux.iter().map(|c| c.join(" ")).collect()
    }

    /// The read after the pane's id: the mark, its reason and the queued review's buffer, in that
    /// order.
    #[test]
    fn the_read_is_the_mark_its_reason_and_the_queued_buffer() {
        assert_eq!(
            read("pending", "x", "cockpit-review-5"),
            Read {
                review: "pending".into(),
                err: "x".into(),
                queued: "cockpit-review-5".into(),
            }
        );
    }

    /// #944, #959, #960, #2146: --delta's exit decides the mark. 0 sets it, 1 clears it, and every
    /// other exit keeps it and says why, a signal as bash numbers it, with tmux-review's first line.
    /// 2 says that line alone, as a pane list it could not read gives one (#2718), and with none
    /// that the diff cannot be read.
    #[test]
    fn the_deltas_exit_sets_clears_or_keeps_the_mark_and_says_why() {
        let k = |w: &str| ("pending".to_string(), w.to_string());
        assert_eq!(of_exit("pending", 0, b""), k(""));
        assert_eq!(of_exit("pending", 1, b""), (String::new(), String::new()));
        assert_eq!(
            of_exit("pending", 2, b"tmux cut the pane listing three times\tnow\nmore"),
            k("tmux cut the pane listing three times now")
        );
        assert_eq!(of_exit("pending", 2, b""), k("the diff cannot be read"));
        assert_eq!(of_exit("pending", 2, b"\n"), k("the diff cannot be read"));
        assert_eq!(of_exit("pending", 3, b""), k("tmux-review cannot load"));
        assert_eq!(
            of_exit("pending", 5, b"cockpit: no board\tthere\nmore"),
            k("tmux-review cannot run (exit 5): cockpit: no board there")
        );
        assert_eq!(of_exit("pending", 126, b""), k("tmux-review cannot run (exit 126)"));
        assert_eq!(of_exit("", 137, b""), (String::new(), "tmux-review cannot run (exit 137)".into()));
        assert_eq!(of_exit("", 4, b"\n"), (String::new(), "tmux-review cannot run (exit 4)".into()));
    }

    /// #960, #1312, #2112: a changed mark is its write and a recount, a changed reason its write, and
    /// a new one said with the label. No change writes nothing.
    #[test]
    fn a_change_is_written_with_a_recount_and_a_new_reason_said() {
        let asked = std::cell::Cell::new(0);
        let label = || {
            asked.set(asked.get() + 1);
            "s:1 · t".to_string()
        };
        let fx = plan("%5", &read("", "", ""), "pending", "", &label);
        assert_eq!(calls(&fx), [PENDING]);
        assert_eq!((fx.state, fx.say), (Some(Req::Recount), None));
        let fx = plan("%5", &read("pending", "x", ""), "", "", &label);
        assert_eq!(
            calls(&fx),
            [
                "set-option -pqu -t %5 @cockpit_review ; set-option -pqu -t %5 @cockpit_review",
                "set-option -pqu -t %5 @cockpit_review_err"
            ]
        );
        assert_eq!(fx.state, Some(Req::Recount));
        let fx = plan("%5", &read("pending", "", ""), "pending", "the diff cannot be read", &label);
        assert_eq!(calls(&fx), ["set-option -pq -t %5 @cockpit_review_err the diff cannot be read"]);
        assert_eq!(
            (fx.state, fx.say.as_deref()),
            (None, Some("the ◆ of s:1 · t cannot be updated: the diff cannot be read"))
        );
        let fx = plan(
            "%5",
            &read("pending", "the diff cannot be read", ""),
            "pending",
            "the diff cannot be read",
            &label,
        );
        assert!(fx.tmux.is_empty() && fx.state.is_none() && fx.say.is_none());
        assert_eq!(asked.get(), 1, "the label is asked for a new reason alone");
    }

    /// #315, #1561, Q7 of #2112's S4 plan: a held Stop plans nothing, and so does a Stop with no pane
    /// or a gone pane. No delta runs for them, here a stand-in that finds a change.
    #[test]
    fn a_held_stop_or_no_pane_plans_nothing() {
        let stop = |tasks: &str| format!(r#"{{"hook_event_name":"Stop","session_id":"s1","background_tasks":[{tasks}]}}"#);
        let held = stop(r#"{"id":"b1","type":"shell"}"#);
        let plain = stop("");
        let f = crate::hook::apply::tests::fixture("rg-held");
        let tool = f.0.join("tmux-review");
        exec::write_exec(&tool, "#!/bin/sh\nexit 0\n");
        let on = |p: &str, said: &str, pane: Option<&'static str>| {
            let ev = event::read(Verb::SubReconcile, p.as_bytes()).expect("the payload types");
            let cx = Ctx {
                now: 0,
                us: 0,
                pane,
                config: None,
                said: Some(said),
                tmux_review: Some(tool.as_path()),
                root: None,
                tmux: None,
                rewake_cap: "",
                sets: true,
                faulted: false,
                claude_pid: None,
            };
            ReviewGate.on(&ev, &cx).expect("no fault")
        };
        let none = |p: &str, said: &str, pane: Option<&'static str>| {
            let fx = on(p, said, pane);
            assert!(fx.tmux.is_empty() && fx.state.is_none() && fx.say.is_none(), "{p} {said:?}");
        };
        none(&held, "%5\u{1f}pending\u{1f}x\u{1f}\n", Some("%5"));
        none(&plain, "%5\u{1f}\u{1f}\u{1f}\n", None);
        none(&plain, "\u{1f}\u{1f}\u{1f}\n", Some("%5"));
        let fx = on(&plain, "%5\u{1f}\u{1f}\u{1f}\n", Some("%5"));
        assert_eq!(calls(&fx), [PENDING], "nothing queued runs the delta");
    }

    /// The drain's call on %5 for the pid 42, as review-gate made it (PR 2 of #2112).
    const CALL: [&str; 7] = [
        "if-shell",
        "-F",
        "-t",
        "%5",
        "#{==:#{@cockpit_review_queued},cockpit-review-5}",
        "set-option -pqu -t %5 @cockpit_review_queued ; set-option -pqu -t %5 @cockpit_review_queued ; set-buffer -b cockpit-review-5 -n cockpit-review-5-drain-42 ; show-buffer -b cockpit-review-5-drain-42 ; delete-buffer -b cockpit-review-5-drain-42",
        "if-shell -F -t %5 '#{?#{&&:#{@cockpit_review_queued},#{!=:#{@cockpit_review_queued},cockpit-review-5}},1,0}' { display-message -p -t %5 'cockpit-drain-42:#{@cockpit_review_queued}' ; set-option -pu -t %5 @cockpit_review_queued }",
    ];

    /// #2112: the drain is one call, and its answer names what it did: text handed over, its
    /// trailing newlines trimmed, nothing a review a paste took, the mark another buffer's name
    /// lost, a failed exit the pane's own buffer lost, and a call tmux did not answer or could not
    /// run unchecked. An empty option and a guard make no call, and a hand-set value never enters
    /// the command.
    #[test]
    fn the_drain_is_one_call_and_its_answer_names_what_it_did() {
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        let run = |value: &str, guard: Option<&str>, said: Result<&str, TmuxError>| {
            let said = said.map(String::from);
            let ask = |a: &[&str]| {
                asked.borrow_mut().push(a.join("\u{1e}"));
                said.clone()
            };
            drain("%5", value, guard, 42, &ask)
        };
        let q = "cockpit-review-5";
        assert_eq!(
            run(q, None, Ok("look at x\nand y\n\n")),
            (Drain::Handed("look at x\nand y".into()), 1)
        );
        assert_eq!(asked.borrow().as_slice(), [CALL.join("\u{1e}")]);
        assert_eq!(run(q, None, Ok("")), (Drain::Taken, 1));
        let foreign = run("x ; kill-server", None, Ok("cockpit-drain-42:x ; kill-server\n"));
        assert_eq!(foreign, (Drain::Lost("x ; kill-server".into()), 1));
        assert!(
            asked.borrow().iter().all(|c| *c == CALL.join("\u{1e}")),
            "the value is in no command"
        );
        assert_eq!(run(q, None, Err(TmuxError::Failed("no buffer".into()))), (Drain::Lost(q.into()), 1));
        for e in [TmuxError::Unreachable, TmuxError::NoAnswer] {
            assert_eq!(run(q, None, Err(e.clone())), (Drain::Unchecked(e.to_string()), 1), "{e:?}");
        }
        let before = asked.borrow().len();
        assert_eq!(run("", None, Ok("x")), (Drain::Nothing, 0));
        let ro = "COCKPIT_READONLY is set";
        assert_eq!(run(q, Some(ro), Ok("x")), (Drain::Unchecked(ro.into()), 0));
        assert_eq!(asked.borrow().len(), before, "no call for an empty option or under a guard");
    }

    /// The drain's take on %5 of the pane's buffer for the pid 42 (#2817): the option set to the
    /// drain's own name twice with -q, the buffer renamed to it and shown, with no else arm.
    const TAKE: [&str; 6] = [
        "if-shell",
        "-F",
        "-t",
        "%5",
        "#{==:#{@cockpit_review_queued},cockpit-review-5}",
        "set-option -pq -t %5 @cockpit_review_queued cockpit-review-5-drain-42 ; set-option -pq -t %5 @cockpit_review_queued cockpit-review-5-drain-42 ; set-buffer -b cockpit-review-5 -n cockpit-review-5-drain-42 ; show-buffer -b cockpit-review-5-drain-42",
    ];

    /// The drain's two unsets of the option on %5 for the pid 42 (#2817), each copy in an if-shell
    /// that compares the option with the drain's own name.
    const UNSETS: [&str; 13] = [
        "if-shell",
        "-F",
        "-t",
        "%5",
        "#{==:#{@cockpit_review_queued},cockpit-review-5-drain-42}",
        "set-option -pqu -t %5 @cockpit_review_queued",
        ";",
        "if-shell",
        "-F",
        "-t",
        "%5",
        "#{==:#{@cockpit_review_queued},cockpit-review-5-drain-42}",
        "set-option -pqu -t %5 @cockpit_review_queued",
    ];

    /// The drain's one call on %5 for the pid 42 for a value of another shape (#2774, #2817).
    const FOREIGN: [&str; 6] = [
        "if-shell",
        "-F",
        "-t",
        "%5",
        "#{?#{m/r:^cockpit-review-5(-drain-[0-9]+)?$,#{@cockpit_review_queued}},0,#{?#{@cockpit_review_queued},1,0}}",
        "display-message -p -t %5 'cockpit-drain-42:#{@cockpit_review_queued}' ; set-option -pu -t %5 @cockpit_review_queued",
    ];

    /// #2817: the drain takes a copy, then releases it. The take sets the option to the drain's own
    /// name, renames the buffer to it and shows it, and consumes nothing. The release deletes that
    /// copy first, then unsets the option twice, each copy only while it names the copy: the delete
    /// is the claim, and a failed delete drops the unsets.
    #[test]
    fn the_drain_takes_a_copy_then_releases_it_with_the_delete_first() {
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        let ask = |a: &[&str]| -> Result<String, TmuxError> {
            asked.borrow_mut().push(a.join("\u{1e}"));
            Ok(if a[0] == "if-shell" { "look at x\n".into() } else { String::new() })
        };
        let (_, calls) = drain("%5", "cockpit-review-5", None, 42, &ask);
        let release = [&["delete-buffer", "-b", "cockpit-review-5-drain-42", ";"][..], &UNSETS[..]].concat();
        assert_eq!(asked.borrow().as_slice(), [TAKE.join("\u{1e}"), release.join("\u{1e}")]);
        assert_eq!(calls, 2);
    }

    /// #2817: a drain's copy, the pane's name, -drain- and digits, is a source the take names, as a
    /// take tmux ran late leaves the option naming it. A take that prints nothing makes no other
    /// call. Any other shape gets the foreign call alone, with the value in no command.
    #[test]
    fn a_drains_copy_is_taken_and_any_other_shape_gets_the_foreign_call() {
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        let ask = |a: &[&str]| -> Result<String, TmuxError> {
            asked.borrow_mut().push(a.join("\u{1e}"));
            Ok(String::new())
        };
        drain("%5", "cockpit-review-5-drain-7", None, 42, &ask);
        let copy = TAKE.map(|a| {
            a.replace("},cockpit-review-5}", "},cockpit-review-5-drain-7}")
                .replace("-b cockpit-review-5 ", "-b cockpit-review-5-drain-7 ")
        });
        assert_eq!(asked.borrow().as_slice(), [copy.join("\u{1e}")]);
        for v in [
            "cockpit-review-5-drain-4a",
            "cockpit-review-5-drain-",
            "cockpit-review-50",
            "x ; kill-server",
        ] {
            asked.borrow_mut().clear();
            drain("%5", v, None, 42, &ask);
            assert_eq!(asked.borrow().as_slice(), [FOREIGN.join("\u{1e}")], "{v}");
        }
    }

    /// #2817: a take that fails, its buffer gone, sends the two unsets alone, as the take may have
    /// set the option to the drain's name before its rename failed.
    #[test]
    fn a_failed_take_sends_the_unsets_alone() {
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        let ask = |a: &[&str]| -> Result<String, TmuxError> {
            asked.borrow_mut().push(a.join("\u{1e}"));
            Err(TmuxError::Failed("no buffer cockpit-review-5".into()))
        };
        let (_, calls) = drain("%5", "cockpit-review-5", None, 42, &ask);
        assert_eq!(asked.borrow().as_slice(), [TAKE.join("\u{1e}"), UNSETS.join("\u{1e}")]);
        assert_eq!(calls, 2);
    }

    /// #2112: an observed plugin and COCKPIT_READONLY each guard the drain, so it makes no call.
    #[test]
    fn an_observed_plugin_or_readonly_makes_no_drain_call() {
        assert_eq!(guard(true, false), None);
        assert_eq!(guard(false, false), Some("review-gate is observed"));
        assert_eq!(guard(true, true), Some("COCKPIT_READONLY is set"));
    }

    /// #2112: what a Stop does after its drain. A review handed over is the line on stdout and
    /// running, with no delta and no ◆. One a paste took runs the ◆ and says nothing. One lost is
    /// said and the ◆ runs, and a new reason joins the line. One unchecked is said with nothing
    /// written and no delta. A turn ended, so no drain, runs the ◆.
    #[test]
    fn a_stop_hands_a_review_over_or_says_it_lost_and_runs_the_diamond() {
        let ran = std::cell::Cell::new(0);
        let answer = std::cell::RefCell::new(("pending".to_string(), String::new()));
        let delta = |_: &str| {
            ran.set(ran.get() + 1);
            answer.borrow().clone()
        };
        let label = || "s:1 · t".to_string();
        let go = |d: Option<(Drain, u32)>| stop("%5", false, &read("", "", "cockpit-review-5"), d, &delta, &label);
        let mark = vec![PENDING.to_string()];
        let fx = go(Some((Drain::Handed("look at x".into()), 1)));
        let handed = json!({"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": "look at x"}});
        assert_eq!(fx.out, Some(handed));
        assert_eq!(
            (fx.tmux.len(), fx.state, fx.say, fx.calls, ran.get()),
            (0, Some(Req::Running), None, 1, 0)
        );
        let fx = go(Some((Drain::Taken, 1)));
        assert_eq!(
            (calls(&fx), fx.state, fx.say, fx.out, fx.calls),
            (mark.clone(), Some(Req::Recount), None, None, 1)
        );
        let lost = "the review queued for s:1 · t is lost: tmux holds no buffer cockpit-review-5 for this pane";
        let fx = go(Some((Drain::Lost("cockpit-review-5".into()), 1)));
        assert_eq!((calls(&fx), fx.say.as_deref()), (mark.clone(), Some(lost)));
        *answer.borrow_mut() = (String::new(), "the diff cannot be read".into());
        let fx = go(Some((Drain::Lost("cockpit-review-5".into()), 1)));
        let both = format!("{lost}; the ◆ of s:1 · t cannot be updated: the diff cannot be read");
        assert_eq!(fx.say, Some(both));
        let before = ran.get();
        let fx = go(Some((Drain::Unchecked("no server running".into()), 1)));
        assert!(fx.tmux.is_empty() && fx.state.is_none() && fx.out.is_none(), "nothing written");
        let unchecked = "the review queued for s:1 · t cannot be handed over: no server running";
        assert_eq!((fx.say.as_deref(), ran.get()), (Some(unchecked), before));
        *answer.borrow_mut() = ("pending".into(), String::new());
        let fx = go(None);
        assert_eq!((calls(&fx), fx.calls), (mark, 0));
    }

    /// review-gate's files for %5 on the server /zz in the fixture `name`, review/ made.
    fn files(name: &str) -> (crate::hook::apply::tests::Fix, Files) {
        let f = crate::hook::apply::tests::fixture(name);
        let files = Files::of(&f.0, "/zz/default,1,0", "%5");
        std::fs::create_dir_all(&files.dir).unwrap();
        (f, files)
    }

    /// #52: a concession that is a plain file younger than an hour ends the turn with its first
    /// line, control characters dropped, and removes it and the count. One older is removed unsaid
    /// and the Stop goes on. An empty one gives no reason, and a link is neither read nor removed.
    /// With no state folder there is none.
    #[test]
    fn a_concession_ends_the_turn_within_the_hour_and_a_link_is_none() {
        let (f, fs) = files("rg-concede");
        let at = fs.dir.join(fs.concede());
        let mtime = |p: &Path| u64::try_from(std::fs::metadata(p).unwrap().mtime()).unwrap();
        std::fs::write(&at, "blocked by\x07 a rule\nmore\n").unwrap();
        let both = Op::Remove {
            dir: Dir::Review,
            names: vec![fs.count(), fs.concede()],
        };
        let fx = arm(Some(&fs), false, mtime(&at) + 3599, 10);
        let why = json!({"continue": false, "stopReason": "cockpit: the agent conceded the goal: blocked by a rule"});
        assert_eq!((fx.out, fx.files), (Some(why), vec![both]));
        let fx = arm(Some(&fs), false, mtime(&at) + 3601, 10);
        let stale = Op::Remove {
            dir: Dir::Review,
            names: vec![fs.concede()],
        };
        assert_eq!((fx.out, fx.files), (None, vec![stale]));
        std::fs::write(&at, "\n").unwrap();
        let fx = arm(Some(&fs), false, mtime(&at), 10);
        assert_eq!(
            fx.out.expect("an end")["stopReason"],
            "cockpit: the agent conceded the goal: no reason given"
        );
        std::fs::remove_file(&at).unwrap();
        let real = f.0.join("real");
        std::fs::write(&real, "why\n").unwrap();
        std::os::unix::fs::symlink(&real, &at).unwrap();
        let fx = arm(Some(&fs), false, mtime(&real), 10);
        assert!(fx.out.is_none() && fx.files.is_empty(), "a link is no concession");
        let fx = arm(None, true, mtime(&real), 1);
        assert!(fx.out.is_none() && fx.files.is_empty(), "no state folder");
    }

    /// #52: a Stop sent back counts one more and ends the turn at the cap, the count and the
    /// concession removed, and any other Stop drops the count. 0 turns the cap off, a count that is
    /// no number starts again, and an unset value, a word or 10 digits are 10.
    #[test]
    fn the_rewake_cap_counts_a_chain_and_ends_it_at_the_cap() {
        let caps = ["", "3", "0", "x", "-1", "+3", "\u{663}", "999999999", "9999999999"].map(cap);
        assert_eq!(
            caps,
            [10, 3, 0, 10, 10, 10, 10, 999_999_999, 10],
            "a sign or a non-ASCII digit is no number"
        );
        let (_f, fs) = files("rg-cap");
        let count = |n: &str| Op::Replace {
            dir: Dir::Review,
            name: fs.count(),
            text: n.into(),
        };
        let put = |n: &str| std::fs::write(fs.dir.join(fs.count()), n).unwrap();
        assert_eq!(arm(Some(&fs), true, 0, 3).files, [count("1")]);
        put("1");
        assert_eq!(arm(Some(&fs), true, 0, 3).files, [count("2")]);
        put("2");
        let fx = arm(Some(&fs), true, 0, 3);
        let why = "cockpit: 3 stop-hook rewakes in one turn (@cockpit_rewake_cap 3); /goal clear ends the goal, a new prompt resumes it";
        assert_eq!(fx.out, Some(json!({"continue": false, "stopReason": why})));
        let both = Op::Remove {
            dir: Dir::Review,
            names: vec![fs.count(), fs.concede()],
        };
        assert_eq!(fx.files, [both]);
        assert_eq!(arm(Some(&fs), true, 0, 0).files, [count("3")], "0 turns the cap off");
        put("junk");
        assert_eq!(arm(Some(&fs), true, 0, 3).files, [count("1")]);
        let drop = Op::Remove {
            dir: Dir::Review,
            names: vec![fs.count()],
        };
        assert_eq!(arm(Some(&fs), false, 0, 3).files, [drop]);
        std::fs::remove_file(fs.dir.join(fs.count())).unwrap();
        assert!(arm(Some(&fs), false, 0, 3).files.is_empty(), "no count, nothing removed");
    }

    /// #2112: a label tmux cannot give is said as the pane's id with why, for either reason.
    #[test]
    fn a_label_read_that_fails_names_the_pane_by_its_id_and_why() {
        assert_eq!(named_by("%5", Err(NoLabel::Gone)), "%5 (tmux has no such pane or did not answer)");
        assert_eq!(named_by("%5", Err(NoLabel::ListUnread)), "%5 (tmux did not answer the agent list)");
    }

    /// #1992, #2112: when the walk faults, a Stop plans its cap alone: no drain call, no delta and
    /// no pane write, here with a review queued and a tmux-review that would set the ◆.
    #[test]
    fn a_faulted_walk_plans_the_concession_and_the_cap_alone() {
        use std::os::unix::fs::PermissionsExt;
        let (f, fs) = files("rg-faulted");
        let (tool, ran) = (f.0.join("tmux-review"), f.0.join("ran"));
        std::fs::write(&tool, format!("#!/bin/sh\n: > '{}'\nexit 0\n", ran.display())).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = r#"{"hook_event_name":"Stop","session_id":"s1","stop_hook_active":true}"#;
        let ev = event::read(Verb::SubReconcile, p.as_bytes()).expect("the payload types");
        let cx = Ctx {
            now: 0,
            us: 0,
            pane: Some("%5"),
            config: None,
            said: Some("%5\u{1f}\u{1f}\u{1f}cockpit-review-5\n"),
            tmux_review: Some(tool.as_path()),
            root: Some(f.0.as_path()),
            tmux: Some("/zz/default,1,0"),
            rewake_cap: "1",
            sets: true,
            faulted: true,
            claude_pid: None,
        };
        let fx = ReviewGate.on(&ev, &cx).expect("no fault");
        let why = "cockpit: 1 stop-hook rewakes in one turn (@cockpit_rewake_cap 1); /goal clear ends the goal, a new prompt resumes it";
        assert_eq!(fx.out, Some(json!({"continue": false, "stopReason": why})));
        let both = Op::Remove {
            dir: Dir::Review,
            names: vec![fs.count(), fs.concede()],
        };
        assert_eq!(
            (fx.files, fx.tmux.len(), fx.state, fx.say, fx.calls),
            (vec![both], 0, None, None, 0)
        );
        assert!(!ran.exists(), "no delta");
    }

    /// #959, #2112: a tmux-review that is missing answers 127 and one past the bound is named, with
    /// COCKPIT_TMUX_REVIEW unset said as such. Each keeps the mark.
    #[test]
    fn a_delta_that_cannot_run_or_answer_keeps_the_mark_and_says_why() {
        assert_eq!(
            delta("pending", None, "%5"),
            ("pending".into(), "tmux-review cannot run: COCKPIT_TMUX_REVIEW is not set".into())
        );
        assert_eq!(
            delta("pending", Some(Path::new("/nonexistent/tmux-review")), "%5"),
            ("pending".into(), "tmux-review cannot run (exit 127)".into())
        );
    }
}
