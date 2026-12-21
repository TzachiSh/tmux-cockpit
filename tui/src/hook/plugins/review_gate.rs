//! review-gate (#2112): the plugin that keeps a pane's ◆, `@cockpit_review`, at a Stop under
//! `sub-reconcile`, as review-gate's flag_pane did. It reads the mark, its reason and the queued
//! review's option, `@cockpit_review_queued`, in the dispatch's one read ([`READ`]). A queued
//! review waits in a tmux buffer the option names, and it is the drain's, review-gate's still,
//! which hands it over and skips the ◆, so with one queued the plugin plans nothing. The drain alone
//! writes the option and says a review lost: the plugin only reads it, as a Stop's hooks run in
//! parallel and so the one that unsets the option owns what follows. With the option set, one more
//! tmux call looks for the buffer and reads the option again ([`waits`]). A buffer that is gone
//! while the option is still set is the drain's to say lost, and the Stop runs as with nothing
//! queued. A Stop paused on
//! a task that holds the pane ([`subs::held`]) keeps the mark and its reason. Any other Stop runs
//! `tmux-review --delta` on the pane, under [`BOUND`] ([`delta`]): 0 is a change to review,
//! pending, 1 a clean tree or one only other live sessions changed, no mark, and any other answer
//! leaves the mark and names why in `@cockpit_review_err` ([`of_exit`]). A changed mark is a pane
//! write and [`Req::Recount`], so the window's, the session's and the fleet's sums count it,
//! whatever the pane-state plugin plans: after its done, the recount repeats done's tail. The
//! recount is a tmux call of its own after the dispatch's first ([`crate::panestate::alone`]). A
//! changed reason is written, and a new one is said, the pane named by its label, as the verb's
//! error after the writes (#960, #1312, #1407). A read that tmux cut never gets here: the
//! dispatcher's one read fails on it ([`crate::data::options_and_reads`], #2414).
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::subs;
use crate::panel::capture::{ErrOut, Unended, bounded, ended, unwaited};
use crate::panestate::Req;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const STATE: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::FleetOpts), Cap::State(Scope::Board)];

static GRANTS: &[Grant] = &[Grant {
    event: Event::Stop,
    matcher: None,
    caps: STATE,
}];

/// The pane read: the pane's id, which a pane that is gone answers empty (#2336), the mark, its
/// reason and the queued review's buffer.
const READ: &str = "#{pane_id}\u{1f}#{@cockpit_review}\u{1f}#{@cockpit_review_err}\u{1f}#{@cockpit_review_queued}";

/// How long `tmux-review --delta` may take: under the 5 s Claude Code gave review-gate's whole Stop
/// entry (Q5 of #2112's S4 plan). Past it the child is killed with its group.
pub const BOUND: Duration = Duration::from_secs(4);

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
        let Some((pane, rest)) = cx.pane.zip(cx.said).and_then(|(p, s)| Some((p, crate::data::pane_answer(p, s)?))) else {
            return Ok(Effects::default());
        };
        let ask = |a: &[&str]| crate::data::tmux_said(a).map_err(|e| e.to_string());
        let label = || crate::data::label_of(pane).map_or_else(|_| "the pane".into(), |l| l.spelled("·"));
        Ok(stop(
            pane,
            subs::held(e).held > 0,
            &Read::of(&rest),
            &ask,
            &|r| delta(r, cx.tmux_review, pane),
            &label,
        ))
    }
}

/// A Stop's writes on `pane` from `read`. A queued review ([`waits`]) plans nothing, and one whose
/// buffer is gone goes on as with none: a `held` Stop keeps the mark and its reason, and any other
/// takes them from `delta`. `ask` is the one tmux call of the check, and `label` names the pane on
/// a line said: a check that tmux fails is said as the ◆'s, with nothing written.
fn stop(
    pane: &str,
    held: bool,
    read: &Read,
    ask: &dyn Fn(&[&str]) -> Result<String, String>,
    delta: &dyn Fn(&str) -> (String, String),
    label: &dyn Fn() -> String,
) -> Effects {
    match waits(pane, &read.queued, ask) {
        Waits::No | Waits::Gone => {}
        Waits::Drains => return Effects::default(),
        Waits::Unchecked(why) => {
            return Effects {
                say: Some(format!("the ◆ of {} cannot be updated: {why}", label())),
                ..Effects::default()
            };
        }
    }
    let (want, err) = if held {
        (read.review.clone(), read.err.clone())
    } else {
        delta(&read.review)
    };
    plan(pane, read, &want, &err, label)
}

/// What the queued review's option says at a Stop ([`stop`]).
#[derive(Debug, PartialEq)]
enum Waits {
    /// The option is empty: nothing is queued.
    No,
    /// The buffer is there, so the drain hands it over, or the option is gone too, so the drain
    /// took it since the dispatch's read.
    Drains,
    /// The option is still set and names no buffer of the pane there: the drain says it lost.
    Gone,
    /// The check's tmux call failed: tmux's words.
    Unchecked(String),
}

/// Whether the review the option `value` on `pane` names waits ([`Waits`]). An empty one is
/// [`Waits::No`] with no call. A value that is no buffer name of the pane
/// ([`crate::hook::review::queued`]) is gone with no call. Else one tmux call, `ask`, looks for
/// the buffer and then reads the option again, in that order: tmux runs one client's commands one
/// after another, and the drain unsets the option before it reads the buffer, so a buffer gone with
/// the option still set is gone, and one gone with the option gone was taken by the drain, which
/// hands it over or says it lost (#2112).
fn waits(pane: &str, value: &str, ask: &dyn Fn(&[&str]) -> Result<String, String>) -> Waits {
    if value.is_empty() {
        return Waits::No;
    }
    let Some(name) = crate::hook::review::queued(pane, value) else {
        return Waits::Gone;
    };
    let only = format!("#{{==:#{{buffer_name}},{name}}}");
    let call = [
        "list-buffers",
        "-F",
        "buffer",
        "-f",
        &only,
        ";",
        "display-message",
        "-p",
        "-t",
        pane,
        "armed #{@cockpit_review_queued}",
    ];
    match ask(&call) {
        Err(why) => Waits::Unchecked(why),
        Ok(out) if out.lines().any(|l| l == "buffer") => Waits::Drains,
        Ok(out) if out.lines().any(|l| l.strip_prefix("armed ").is_some_and(|v| !v.is_empty())) => Waits::Gone,
        Ok(_) => Waits::Drains,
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
/// the mark: 2 the diff cannot be read, 3 tmux-review cannot load, and any other cannot run, with
/// the exit, then the first line of what tmux-review said, as for 5 its refusal of the board.
fn of_exit(review: &str, rc: i32, err: &[u8]) -> (String, String) {
    let why = match rc {
        0 => return ("pending".into(), String::new()),
        1 => return (String::new(), String::new()),
        2 => "the diff cannot be read".into(),
        3 => "tmux-review cannot load".into(),
        _ => {
            let said = String::from_utf8_lossy(err);
            let line: String = said
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            let line = line.trim();
            if line.is_empty() {
                format!("tmux-review cannot run (exit {rc})")
            } else {
                format!("tmux-review cannot run (exit {rc}): {line}")
            }
        }
    };
    (review.to_string(), why)
}

/// The writes for the mark `want` and the reason `err` on `pane`, from `read`: the mark set or unset
/// when it changes, with [`Req::Recount`], and the reason when it changes, a new one said with the
/// pane's label, `label`, asked only then (#1407).
fn plan(pane: &str, read: &Read, want: &str, err: &str, label: &dyn Fn() -> String) -> Effects {
    let opt = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<String>>();
    let mut fx = Effects::default();
    if read.review != want {
        fx.tmux.push(if want.is_empty() {
            opt(&["set-option", "-pu", "-t", pane, "@cockpit_review"])
        } else {
            opt(&["set-option", "-p", "-t", pane, "@cockpit_review", want])
        });
        fx.state = Some(Req::Recount);
    }
    if err != read.err {
        if err.is_empty() {
            fx.tmux.push(opt(&["set-option", "-pu", "-t", pane, "@cockpit_review_err"]));
        } else {
            fx.tmux.push(opt(&[
                "set-option",
                "-p",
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

    fn read(review: &str, err: &str, queued: &str) -> Read {
        Read::of(&format!("{review}\u{1f}{err}\u{1f}{queued}"))
    }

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
    #[test]
    fn the_deltas_exit_sets_clears_or_keeps_the_mark_and_says_why() {
        let k = |w: &str| ("pending".to_string(), w.to_string());
        assert_eq!(of_exit("pending", 0, b""), k(""));
        assert_eq!(of_exit("pending", 1, b""), (String::new(), String::new()));
        assert_eq!(of_exit("pending", 2, b"x"), k("the diff cannot be read"));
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
        assert_eq!(calls(&fx), ["set-option -p -t %5 @cockpit_review pending"]);
        assert_eq!((fx.state, fx.say), (Some(Req::Recount), None));
        let fx = plan("%5", &read("pending", "x", ""), "", "", &label);
        assert_eq!(
            calls(&fx),
            ["set-option -pu -t %5 @cockpit_review", "set-option -pu -t %5 @cockpit_review_err"]
        );
        assert_eq!(fx.state, Some(Req::Recount));
        let fx = plan("%5", &read("pending", "", ""), "pending", "the diff cannot be read", &label);
        assert_eq!(calls(&fx), ["set-option -p -t %5 @cockpit_review_err the diff cannot be read"]);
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
        use std::os::unix::fs::PermissionsExt;
        let stop = |tasks: &str| format!(r#"{{"hook_event_name":"Stop","session_id":"s1","background_tasks":[{tasks}]}}"#);
        let held = stop(r#"{"id":"b1","type":"shell"}"#);
        let plain = stop("");
        let f = crate::hook::apply::tests::fixture("rg-held");
        let tool = f.0.join("tmux-review");
        std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let on = |p: &str, said: &str, pane: Option<&'static str>| {
            let ev = event::read(Verb::SubReconcile, p.as_bytes()).expect("the payload types");
            let cx = Ctx {
                now: 0,
                us: 0,
                pane,
                config: None,
                said: Some(said),
                tmux_review: Some(tool.as_path()),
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
        assert_eq!(
            calls(&fx),
            ["set-option -p -t %5 @cockpit_review pending"],
            "nothing queued runs the delta"
        );
    }

    /// #2112: a queued review's check. An empty option makes no call. A buffer there, or one gone
    /// with the option gone too (the drain took it), plans nothing and runs no delta. A buffer gone
    /// with the option still set, or a value that is no buffer name of the pane (with no call), runs
    /// the delta as with nothing queued, and the plugin writes no option and says nothing of it: the
    /// drain owns the option and says it lost. A check tmux fails is said as the ◆'s, with nothing
    /// written.
    #[test]
    fn a_queued_review_is_checked_and_one_whose_buffer_is_gone_left_to_the_drain() {
        let calls_made = std::cell::RefCell::new(Vec::<String>::new());
        let answer = std::cell::RefCell::new(Ok::<String, String>(String::new()));
        let ask = |a: &[&str]| {
            calls_made.borrow_mut().push(a.join(" "));
            answer.borrow().clone()
        };
        let ran = std::cell::Cell::new(0);
        let delta = |_: &str| {
            ran.set(ran.get() + 1);
            ("pending".to_string(), String::new())
        };
        let label = || "s:1 · t".to_string();
        let run = |q: &str, said: Result<&str, &str>| {
            *answer.borrow_mut() = said.map(String::from).map_err(String::from);
            stop("%5", false, &read("", "", q), &ask, &delta, &label)
        };
        let mark = vec!["set-option -p -t %5 @cockpit_review pending".to_string()];
        let fx = run("", Ok(""));
        assert_eq!((calls(&fx), calls_made.borrow().len(), ran.get()), (mark.clone(), 0, 1));
        for there in ["buffer\narmed cockpit-review-5\n", "armed \n"] {
            let fx = run("cockpit-review-5", Ok(there));
            assert!(fx.tmux.is_empty() && fx.state.is_none() && fx.say.is_none(), "{there:?}");
        }
        assert_eq!(ran.get(), 1, "no delta for a queued or drained review");
        assert_eq!(
            calls_made.borrow()[0],
            "list-buffers -F buffer -f #{==:#{buffer_name},cockpit-review-5} ; display-message -p -t %5 armed #{@cockpit_review_queued}"
        );
        let fx = run("cockpit-review-5", Ok("armed cockpit-review-5\n"));
        assert_eq!((calls(&fx), fx.state, fx.say), (mark.clone(), Some(Req::Recount), None));
        let before = calls_made.borrow().len();
        let fx = run("x ; kill-server", Ok(""));
        assert_eq!(calls_made.borrow().len(), before, "no call for a value that is no buffer name");
        assert_eq!((calls(&fx), fx.say), (mark, None));
        assert_eq!(ran.get(), 3, "a delta for each review whose buffer is gone");
        let fx = run("cockpit-review-5", Err("no server running"));
        assert!(fx.tmux.is_empty() && fx.state.is_none(), "nothing written");
        assert_eq!(fx.say.as_deref(), Some("the ◆ of s:1 · t cannot be updated: no server running"));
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
