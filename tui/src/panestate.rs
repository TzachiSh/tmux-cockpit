//! A pane's agent state and the bar's sums that follow it (#2112, #174, #222, #448): the one
//! guarded tmux call that writes `@panestate` and its ask, stamp and counts, and wakes every
//! board in the same call. The poller ([`crate::poll`]) writes each pane it owns through [`poll()`].
//! `cockpit-tui state recount %N` writes a pane's sums after its review mark changes
//! ([`recount()`]), and `cockpit-tui state sweep [SEQ]` writes every window's, session's and the
//! fleet's ([`sweep()`]), each for scripts/agent-state's verb of the same name ([`main`]).
//! `cockpit-tui state <verb> %N` is a request ([`request()`]), cockpit-event's through
//! `agent-state request`. The hook's pane-state plugin writes TeammateIdle's wake through
//! the same send ([`send`], #2112).
//!
//! Every request, each of the eight verbs cockpit-event sends, comes from
//! here, and so does the poller's call and every hook's state, the agent view's relayed ones too
//! (#2112). No script builds a state call, so the formats, put's clause, the sums, the wake and
//! the guard ([`guard`]) live here alone.
//!
//! Every set redraws, so each write is a compare in the server: a state already held writes
//! nothing. tmux 3.7+ cuts a format that runs past 100 ms to "" from that point on (#707), so
//! each test reads 1 only when its compare was whole, and anything else writes.
use crate::board::is_pane_id;
use crate::branch::semi_esc;
use crate::data::agents::{all_digits, mark_gone, proc_root};
use crate::data::{GLOB_FIELD, HELD, Launch, NOT_POPUP, TmuxError, acts, no_agent, runs_agent, tmux_said, tmux_set, tmux_write_said};
use crate::out;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A pane's agent state as the poller writes it: claude's job state, mapped (`poll::tick`). The
/// set is closed, so no other word reaches tmux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    NeedsInput,
    Error,
    Done,
    Off,
}

impl State {
    /// The word `@panestate` holds, the one the hooks write too (docs/reference/states.md). Off is
    /// no word: it unsets the option.
    pub fn word(self) -> &'static str {
        match self {
            State::Running => "running",
            State::NeedsInput => "needs-input",
            State::Error => "error",
            State::Done => "done",
            State::Off => "off",
        }
    }
}

/// The most characters of an ask `@panestate_msg` keeps.
const ASK_MAX: usize = 120;

/// Whether a pane is an agent, for each walk below: not cockpit's own popup (#1248), and its
/// command in `@cockpit_agents_glob`. `%NP%` is [`NOT_POPUP`].
const AGENT: &str = "#{?%NP%,#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},0}";

// The formats, each written once per stamp into `@cockpit_fmt_<name>` (#713), with `%A%` for
// [`AGENT`]. Worst state in the window: needs-input, error, running, done, then idle for an
// agent with no state.
const STATE: &str = "#{?#{m:*needs-input*,#{P:#{?%A%,#{@panestate},} }},needs-input,#{?#{m:*error*,#{P:#{?%A%,#{@panestate},} }},error,#{?#{m:*running*,#{P:#{?%A%,#{@panestate},} }},running,#{?#{m:*done*,#{P:#{?%A%,#{@panestate},} }},done,#{?#{m:*A*,#{P:#{?%A%,A,}}},idle,}}}}}";
/// An agent in the window holds an unread review: the tab's diamond.
const REVIEW: &str = "#{?#{m:*pending*,#{P:#{?%A%,#{@cockpit_review},} }},1,}";
/// The agents waiting and failed in the session, and in every session.
const SNB: &str = "#{n:#{W:#{P:#{?#{==:#{@panestate},needs-input},#{?%A%,x,},}}}}";
const SNE: &str = "#{n:#{W:#{P:#{?#{==:#{@panestate},error},#{?%A%,x,},}}}}";
const NB: &str = "#{n:#{S:#{W:#{P:#{?#{==:#{@panestate},needs-input},#{?%A%,x,},}}}}}";
const NE: &str = "#{n:#{S:#{W:#{P:#{?#{==:#{@panestate},error},#{?%A%,x,},}}}}}";
/// The panes with a pending review, and the background subagents running, in every session.
const NR: &str = "#{n:#{S:#{W:#{P:#{?#{==:#{@cockpit_review},pending},#{?%A%,x,},}}}}}";
const NS: &str = "#{n:#{S:#{W:#{P:#{?%A%,#{R:x,#{@cockpit_subs}},}}}}}";
/// The bar's fleet marks, which read the counts the sums write just before it. `%NR%` and `%NS%`
/// are [`NR`] and [`NS`]. Touch mode is a client's, so its test is stored escaped.
const FLEET: &str = "#{?#{e|>:#{@cockpit_fleet_nb},0},#[fg=themered bold]▲#{@cockpit_fleet_nb}#[default] ,}#{?#{e|>:#{@cockpit_fleet_ne},0},#[fg=themecyan]✕#{@cockpit_fleet_ne}#[default] ,}#{?#{e|>:%NR%,0},#[fg=thememagenta]◆%NR%#[default] ,}#{?#{e|>:%NS%,0},##{?##{E:@cockpit_is_touch#}#,#,#[fg=themeyellow]✦%NS%#[default] #},}";
/// The gauge cells the bar's tab budget takes off.
const CELLS: &str = "#{n:#{W:#{?#{E:@cockpit_ctx_on},xx#{@panestate_ctx}x,}}}";

/// The eight formats by name, in the order the stamp reads them.
fn formats() -> [(&'static str, String); 8] {
    let agent = AGENT.replace("%NP%", NOT_POPUP);
    let a = |t: &str| t.replace("%A%", &agent);
    let fleet = FLEET.replace("%NR%", &a(NR)).replace("%NS%", &a(NS));
    [
        ("state", a(STATE)),
        ("review", a(REVIEW)),
        ("snb", a(SNB)),
        ("sne", a(SNE)),
        ("nb", a(NB)),
        ("ne", a(NE)),
        ("fleet", fleet),
        ("cells", CELLS.to_string()),
    ]
}

/// POSIX cksum(1) of `b`: the CRC with polynomial 0x04C11DB7, the length after the bytes, and the
/// result inverted, as agent-state's stamp reads it.
fn cksum(b: &[u8]) -> u32 {
    fn step(c: u32, x: u8) -> u32 {
        let mut c = c ^ (u32::from(x) << 24);
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 { (c << 1) ^ 0x04C1_1DB7 } else { c << 1 };
        }
        c
    }
    let mut c = b.iter().fold(0, |c, &x| step(c, x));
    let mut n = b.len();
    while n > 0 {
        c = step(c, (n & 0xff) as u8);
        n >>= 8;
    }
    !c
}

/// The formats' version, `@cockpit_fmt_v`: cksum of each name and format joined by single spaces,
/// as agent-state hands `printf '%s' "${fmts[*]}"` to cksum. The pin row holds the two equal, as
/// two stamps would rewrite the formats on every call.
pub fn stamp() -> u32 {
    let joined = formats().map(|(n, f)| format!("{n} {f}")).join(" ");
    cksum(joined.as_bytes())
}

/// The formats' write, made only when `@cockpit_fmt_v` is not this stamp. Its test reads 1 only
/// when nothing is to do, so a cut runs the write.
fn defs() -> String {
    let s = stamp();
    let mut d = format!("if -F '#{{?#{{==:#{{@cockpit_fmt_v}},{s}}},1,0}}' {{}} {{");
    for (n, f) in formats() {
        d += &format!(" set-option -g @cockpit_fmt_{n} '{f}' ;");
    }
    d + &format!(" set-option -g @cockpit_fmt_v {s} }}")
}

/// One sum's clause on target `t`: `opt` in scope `scope` becomes the expansion of the format
/// `name`, written only when it differs. `num` compares as numbers, so an unset sum reads 0. A
/// window's sum that expands empty is unset. The write is tested again and made once more if that
/// fails, so a cut costs one more write. Every set and unset carries -q: tmux expands the option
/// name as a format, a cut reads it as "", and without -q that set would fail, drop the retest
/// after it and exit the client 1, so the state's mark would go unread (#810). The -q also hides a
/// pane gone before the call, which the mark tells instead ([`mark_clause`]).
fn put(t: &str, scope: &str, opt: &str, name: &str, num: bool) -> String {
    let e = if num { "e|" } else { "" };
    let test = format!("#{{?#{{{e}==:#{{E:@cockpit_fmt_{name}}},#{{{opt}}}}},1,0}}");
    let mut set = format!("set {scope}qF -t {t} {opt} '#{{E:@cockpit_fmt_{name}}}'");
    if scope == "-w" {
        set = format!("if -F -t {t} '#{{E:@cockpit_fmt_{name}}}' {{ {set} }} {{ set -wqu -t {t} {opt} }}");
    }
    format!(" ; if -F -t {t} '{test}' {{}} {{ {set} ; if -F -t {t} '{test}' {{}} {{ {set} }} }}")
}

/// Text escaped for tmux's double quotes, which hold the guarded call's body: a backslash, a
/// double quote and a dollar sign each get a backslash. A format holds a double quote
/// ([`NOT_POPUP`]).
fn quoted(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$")
}

/// The end of the guarded call's body for `pane`, as it stands inside the call's double quotes
/// ([`quoted`]): the formats' write, the window's, the session's and the fleet's sums, and the
/// wake of every board, `run-shell -C` of `@cockpit_board_wake` (crate::push). The pin row
/// compares it with agent-state's.
pub fn tail(pane: &str) -> String {
    let mut b = format!(" ; {}", defs());
    b += &win_sums(pane);
    b += &sess_sums(pane);
    b += &fleet_sums(pane);
    b += " ; run-shell -C '#{@cockpit_board_wake}'";
    quoted(&b)
}

/// The window's sums on target `t`: its worst state and its review mark.
fn win_sums(t: &str) -> String {
    put(t, "-w", "@cockpit_win_state", "state", false) + &put(t, "-w", "@cockpit_win_review", "review", false)
}

/// The session's sums on target `t`: its waiting and failed counts, and its gauge cells, compared
/// as numbers, so a session with no gauge is never written.
fn sess_sums(t: &str) -> String {
    put(t, "-", "@cockpit_sess_nb", "snb", false)
        + &put(t, "-", "@cockpit_sess_ne", "sne", false)
        + &put(t, "-", "@cockpit_ctx_all", "cells", true)
}

/// The fleet's sums, global options, with `t` as the target their formats expand on.
fn fleet_sums(t: &str) -> String {
    put(t, "-g", "@cockpit_fleet_nb", "nb", false)
        + &put(t, "-g", "@cockpit_fleet_ne", "ne", false)
        + &put(t, "-g", "@cockpit_fleet", "fleet", false)
}

/// The call that writes `body` on `pane` only when the format `when` reads 1: an if-shell whose
/// skip test reads 1 only for a refusal read whole, and else tests again inside the quoted body,
/// so a #707 cut never skips a write that is due. `body` stands as it goes inside tmux's double
/// quotes ([`quoted`]). agent-state sends the same wrapper for each hook verb.
pub fn guard(pane: &str, when: &str, body: &str) -> Vec<String> {
    let skip = format!("#{{?#{{==:{when},1}},0,1}}");
    let inner = format!("if -F -t {pane} '{skip}' '' \"{body}\"");
    ["if-shell", "-F", "-t", pane, skip.as_str(), "", inner.as_str()]
        .map(String::from)
        .into()
}

/// [`guard`] for a write that is due only on a whole test (#2711, [`Req::Gone`], #1565,
/// [`Req::Killed`]): `body` runs
/// only when `when` reads 1 whole, so a test that a #707 cut reads "" writes nothing: the 1 is
/// chosen after the compare, as in [`put`], since a bare `#{==:...}` cut after its sides split
/// compares two empty sides and reads 1. The inner
/// `if` is there for `body`, which stands as it goes inside tmux's double quotes as [`guard`]'s.
pub fn guard_whole(pane: &str, when: &str, body: &str) -> Vec<String> {
    let run = format!("#{{?#{{==:{when},1}},1,0}}");
    let inner = format!("if -F -t {pane} '{run}' \"{body}\"");
    ["if-shell", "-F", "-t", pane, run.as_str(), inner.as_str()]
        .map(String::from)
        .into()
}

/// Off's body: `@panestate` unset only while it is set.
pub fn off_unset(pane: &str) -> String {
    format!("if -F -t {pane} '#{{?#{{@panestate}},0,1}}' {{}} {{ set-option -pu -t {pane} @panestate }}")
}

/// The clause that clears `@panestate_since` (#225) when it is set, for any state but NeedsInput.
pub fn since_clear(pane: &str) -> String {
    format!(" ; if -F -t {pane} '#{{?#{{@panestate_since}},0,1}}' {{}} {{ set-option -pqu -t {pane} @panestate_since }}")
}

/// The clause that drops the ask and its key (#1403).
pub fn ask_unset(pane: &str) -> String {
    format!(" ; set-option -pqu -t {pane} @panestate_msg ; set-option -pqu -t {pane} @panestate_ask")
}

/// The poller's guarded call for `pane` to `st`, with `now` the unix second, none for a clock
/// before 1970. Nothing is sticky for the poller, but a state already held writes nothing, and Off
/// writes only over a set state. The body sets or unsets `@panestate` and keeps the review mark,
/// as nobody pressed Enter. It stamps `@panestate_since` on NeedsInput, a second the hooks write
/// too (#225), and unsets it for any other state. Any state but NeedsInput drops the ask and its
/// key. Each set carries -q, so a cut option name loses that set alone (#1450). The test of the
/// whole runs twice, and only a whole refusal skips the body.
pub fn poll_call(pane: &str, st: State, now: Option<u64>) -> Vec<String> {
    if st == State::NeedsInput {
        return needs_call(pane, now, "", None);
    }
    let w = st.word();
    let (when, mut body) = if st == State::Off {
        ("#{?#{@panestate},1,0}".to_string(), off_unset(pane))
    } else {
        (
            format!("#{{!=:#{{@panestate}},{w}}}"),
            format!("set-option -pq -t {pane} @panestate {w}"),
        )
    };
    body += &since_clear(pane);
    body += &ask_unset(pane);
    guard(pane, &when, &format!("{}{}", quoted(&body), tail(pane)))
}

/// needs-input's guarded call on `pane`, the poller's and a PermissionRequest's: refused when the
/// pane already waits, so a pane that stays waiting keeps its first stamp (#225). The body sets the
/// state, with `mark`'s line right after the set ([`mark_clause`]), stamps `@panestate_since` with
/// `now` when there is one, keeps the ask, and ends with `more`, clauses that each start with
/// tmux's ` ; `, before the tail. The poller's call has no mark.
fn needs_call(pane: &str, now: Option<u64>, more: &str, mark: Option<Mark>) -> Vec<String> {
    let mut body = format!("set-option -pq -t {pane} @panestate needs-input{}", mark_clause(pane, mark));
    if let Some(n) = now {
        body += &format!(" ; set-option -pq -t {pane} @panestate_since {n}");
    }
    body += more;
    let (when, body) = ("#{!=:#{@panestate},needs-input}", format!("{}{}", quoted(&body), tail(pane)));
    match mark.and_then(|m| m.held) {
        Some(held) => resend(pane, when, held, &body),
        None => guard(pane, when, &body),
    }
}

/// The first word of a state write's mark line (#2719).
const MARK: &str = "cockpit-mark:";

/// Where a state call's mark goes (#2719): `at`, its place among the marked calls of one tmux call,
/// and for a call sent again `held`, the state its mark showed, which `@panestate` must still
/// hold for the guard to pass, so a newer hook's write is never covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mark<'a> {
    at: usize,
    held: Option<&'a str>,
}

/// The mark's clause, right after a guarded body's `@panestate` set and before anything else in
/// it (#2719): `display-message -p` of [`MARK`], the call's place, `@panestate` as it now stands,
/// the pane's id and the server's pid, `:` apart. A guard that refuses prints nothing. The mark
/// holds plain keys only, which tmux 3.8 looks up with no time check (format.c:6589-6597), but the
/// format time limit is checked where format_expand1 starts (format.c:6717), and format_expand1
/// calls format_skip1 at each `#{` (format.c:6799, :4834), which checks it too. So a cut can land
/// at any field: the mark prints empty, or cut after a field, as `cockpit-mark:0:`,
/// `cockpit-mark:0:running:` or `cockpit-mark:0:running:%3:`, or whole, ending in the pid. The
/// pid is last, so a mark that has its pid had each field before it read whole, and only such a
/// mark is read for its state or its pane id. display-message takes a pane that is gone
/// (CMD_FIND_CANFAIL, cmd-display-message.c:46, cmd-find.c:1263) and prints it with every pane
/// field empty and the pid there, so a whole mark with no pane id says the pane is gone, never a
/// cut (#810). The mark must hold no nested expansion (`E:`, `#{?`, an inner `#{`): one could be
/// cut while the pid still prints. None with no mark.
fn mark_clause(pane: &str, mark: Option<Mark>) -> String {
    match mark {
        Some(m) => format!(
            " ; display-message -p -t {pane} '{MARK}{}:#{{@panestate}}:#{{pane_id}}:#{{pid}}'",
            m.at
        ),
        None => String::new(),
    }
}

/// The guarded call sent again on `pane` (#2719): `body`, as it stands inside tmux's double quotes
/// ([`quoted`]), runs only when `@panestate` still equals `held`, the state the mark showed, and
/// `when` reads 1, both read whole ([`guard_whole`]). Unlike [`guard`], whose cut test runs a
/// write that is due, a test the format time limit cuts writes nothing, as a resend that cannot read
/// the state whole must never cover a newer hook's write. Its else body, at both levels
/// ([`cut_else`]), tells a refusal from a cut: silence for the test read whole as 0, a newer write
/// there, and a mark with no pid for anything else, so [`settle`] sends it again. Over needs-input it also needs the ask's
/// key and text unset, as the first call's body had just unset them ([`ask_unset`]): a key or text
/// there is a newer hook's ask, whose needs-input its own guard refused as already there. A newer
/// write of the same state the mark showed, as done over running and running again, is covered,
/// and the next hook puts that right. The resend carries no `@cockpit_fg` refresh, as the first
/// call's body, where only the set was cut, already wrote it: a cut on `@cockpit_fg`'s own name
/// in that body ends only that set, which carries -q, and is left to the next hook, as the ask
/// text's is. The own part's set of `@cockpit_fg` carries -q too ([`own_part`]): without it a cut
/// there would exit the client 1 and leave the mark unread, so no resend could follow.
fn resend(pane: &str, when: &str, held: &str, body: &str) -> Vec<String> {
    let held_test = format!("#{{==:#{{@panestate}},{held}}}");
    let held_test = if held == "needs-input" {
        format!("#{{&&:{held_test},#{{==:#{{@panestate_ask}}#{{@panestate_msg}},}}}}")
    } else {
        held_test
    };
    let test = format!("#{{&&:{held_test},{when}}}");
    let e = cut_else(pane, &test);
    let mut c = guard_whole(pane, &test, body);
    c[5] += &format!(" \"{}\"", quoted(&e));
    c.push(e);
    c
}

/// The else body of a resend whose test is `test` ([`resend`], #2719): nothing when `test`
/// reads 0 whole, a refusal, and else, a cut test, a mark with `@panestate` and no pid, which
/// [`mark_of`] reads as a cut. Its own test chooses its 1 after the compare, as [`guard_whole`]'s
/// does, so a cut there shows the mark too. It only shows: it never writes.
fn cut_else(pane: &str, test: &str) -> String {
    format!("if -F -t {pane} '#{{?#{{==:{test},0}},1,0}}' '' \"display-message -p -t {pane} '{MARK}0:#{{@panestate}}:'\"")
}

/// An ask's text as `@panestate_msg` keeps it, the poller's and a Notification's alike: untrusted
/// text, its control bytes 1 to 31 dropped, then cut to [`ASK_MAX`] characters, as agent-state's
/// notify kept it.
pub fn ask_text(ask: &str) -> String {
    ask.chars().filter(|c| !('\u{1}'..='\u{1f}').contains(c)).take(ASK_MAX).collect()
}

/// The write of the poller's ask `ask` on `pane` for NeedsInput, when `have`, what
/// `@panestate_msg` holds, differs: the text by [`ask_text`], and a trailing `;` kept with a
/// backslash (#1908). None when there is nothing to write.
pub fn ask_call(pane: &str, have: &str, ask: &str) -> Option<Vec<String>> {
    let msg = ask_text(ask);
    if msg.is_empty() || msg == have {
        return None;
    }
    Some(
        ["set-option", "-p", "-t", pane, "@panestate_msg"]
            .map(String::from)
            .into_iter()
            .chain([semi_esc(msg)])
            .collect(),
    )
}

/// The poller's guarded call that writes `st` on `pane` ([`poll_call`]), with the clock's second
/// for NeedsInput's stamp. It reads nothing, so nothing in it can fail to be said: a call tmux
/// refuses is dropped, and the next tick writes again.
pub fn write(pane: &str, st: State) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
    tmux_set(&poll_call(pane, st, now).iter().map(String::as_str).collect::<Vec<_>>());
}

/// The recount of `pane`: the guarded call with a test that always reads 1 and as its body the
/// mark ([`mark_clause`]) and the tail, so its window's, session's and the fleet's sums are written
/// and every board woken, whatever the pane's state, and a pane that is gone is told (#810). It
/// writes nothing of the pane's own.
pub fn recount_call(pane: &str) -> Vec<String> {
    let mark = mark_clause(pane, Some(Mark { at: 0, held: None }));
    guard(pane, "1", &format!("{}{}", &mark[" ; ".len()..], tail(pane)))
}

/// [`recount_call`] sent, with why it failed: tmux refused it or did not answer, or its mark says
/// the pane is gone ([`pane_gone`]).
pub fn recount(pane: &str) -> Result<(), String> {
    let said = tmux_write_said(&recount_call(pane).iter().map(String::as_str).collect::<Vec<_>>())
        .map_err(|e| e.refused_as(|said| format!("tmux refused the call: {said}")))?;
    if pane_gone(&mark_of(&said, 0, pane)) {
        return Err(crate::data::no_pane(pane));
    }
    Ok(())
}

/// A request with a pane argument (#2112): `cockpit-tui state <verb> %N`, which cockpit-event
/// sends through `agent-state request` for each agent-event line. The review-gate plugin plans
/// running in the hook when a Stop hands a queued review over, and so starts a turn (#2112). The
/// set is closed, so no other word
/// reaches tmux. A request carries no payload, so it writes no ask or key, and sets no count of its
/// own: done clears the counts ahead of its guard ([`subs_clear`]), and off drops them with the
/// marks ([`ended_unset`]). Nor does it write the pane's own part (the agent view's mark,
/// `@cockpit_fg`, the config dir and the scrub's note), which the pane's hooks write. Only auto
/// starts auto mode, the draft mark's at a turn end whose queued prompt started no turn (#2806).
/// Prompt, SubagentStart, PreTool, PostTool, Asked, Failed, Stopped, Held, Ended, Notice,
/// Idle and Relayed are the pane-state plugin's alone, for UserPromptSubmit, SubagentStart, PreToolUse,
/// PostToolUse or PostToolUseFailure, PermissionRequest, StopFailure, Stop, SessionEnd and
/// Notification (#2112), and Recount is the review-gate plugin's, for a Stop that changes the ◆.
/// Gone is the sweep's, the poller's and the hook's dispatcher's ([`gone`], [`heal`], #2711), and
/// Killed is the poller's ([`held_ended`], #1565). No word names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Req {
    Running,
    NeedsInput,
    Error,
    Done,
    /// off: a request's, and the pane-state plugin's for a SessionStart, which carries the pane's own
    /// part (#2112). The plugin's names the buffer a review queued for the pane waits in, which the
    /// call deletes last ([`call_with`]); a request reads none, so it deletes none.
    Off(Option<String>),
    /// SessionEnd: off's guard and body with the pane's own part, `@cockpit_fg` taken away, and the
    /// folder the session found put back as [`End`] says ([`end_part`], #323, #1817, #2112), then
    /// the queued review's buffer deleted, as off's.
    Ended(End, Option<String>),
    /// A pane whose claude is gone with no SessionEnd ([`gone`], #2711): off's body and the mark
    /// unset, under a test that reads 1 whole ([`guard_whole`]) only while the pane holds a state,
    /// `@cockpit_claude_pid` is still this mark and the pane runs no agent ([`no_agent`]), with
    /// the queued review's buffer deleted first under the same test.
    Gone(String),
    Interrupted,
    InputEnded,
    /// TeammateIdle's wake: done, or no state, to running, with the review mark and an error kept.
    Wake,
    /// A main turn's start, cockpit-event's `turn.start` (#2799): running from done, error or no
    /// state, never over a waiting ask, and the review mark dropped, as entering running does. Error
    /// too: Claude Code starts a turn on its own after a failed one, an auto continuation once a
    /// usage limit resets, with no prompt hook, and a prompt queued during a turn runs after its
    /// Stop with no prompt hook of its own, as its UserPromptSubmit ran at Enter.
    TurnStart,
    /// The draft mark's auto mode once the prompts it counted are gone with no turn started
    /// (mods/cockpit-events/hooks/draft.js, #2806): no state, only [`auto_part`], the Stop's own,
    /// which runs account-auto while the switch is set and the pane reads done or error in that
    /// same call, as a turn may have started since.
    Auto,
    /// The draft mark's retry once an edit empties the box of a pane auto mode left as spent
    /// (mods/cockpit-events/hooks/draft.js, #2673): [`Req::Auto`]'s run, behind the pane's spent
    /// mark naming its own claude too ([`crate::data::SPENT_MINE`]), in that same call.
    Retry,
    /// UserPromptSubmit: running, after `@cockpit_bg` is unset ([`bg_clear`]).
    Prompt,
    /// SubagentStart: running, but never over a waiting ask with a key (#1403).
    SubagentStart,
    /// PreToolUse: running, over a waiting ask with a key only for a call of the agent that asked
    /// (#1403).
    PreTool(Caller),
    /// PostToolUse: running, over a waiting ask with a key only for the asking agent's call of the
    /// asked tool, the tool's name by [`crate::hook::subs::plain_tool`], empty for one it refuses
    /// (#1403, #1489).
    PostTool(Caller, String),
    /// PermissionRequest: needs-input, after its ask is written ([`ask_writes`], #1330, #1403), or
    /// after the ask's key alone is unset when the payload names no tool.
    Asked(Option<Ask>),
    /// StopFailure of the main thread: error, as [`Req::Error`], then auto mode's account-auto for
    /// the pane ([`auto_part`], #1604), with `limit` when the turn failed on its rate limit.
    Failed(bool),
    /// Stop with no task in flight that holds the pane (#310, #1561): done, as [`Req::Done`], then
    /// auto mode's account-auto for the pane with no limit ([`auto_part`], #1604).
    Stopped,
    /// Stop while tasks that hold the pane run (#310, #313, #1561): no state, as the turn ends and
    /// not the work, only the subagent count, the held count and the held ids, in that order
    /// ([`counts`]). The ids are [`crate::hook::subs::Held::ids`], empty for none (#1565).
    Held(u32, u32, String),
    /// A pane held only by shells and monitors that were each killed (#1565), the poller's
    /// ([`held_ended`]): [`Req::Stopped`]'s writes, the held count and ids unset, done and
    /// auto mode's account-auto, in one body that runs only while `@cockpit_bg_ids` still holds
    /// these ids and done's own guard passes, both read whole ([`guard_whole`]). A prompt, a turn
    /// under way ([`ids_clear`]) or a Stop that came since unset or rewrote the ids, so the poller
    /// never writes done twice or over a newer turn's running.
    Killed(String),
    /// A Notification that asks (#157, #1330): needs-input, as [`Req::NeedsInput`], after what
    /// [`Msg`] does with the ask's text. The ask's key stays as it is.
    Notice(Msg),
    /// A Notification at idle (#157, #1561): off's unset, refused while the pane is done, waits on
    /// a prompt, failed, or a task that holds it runs (`@cockpit_bg`), and with the ask and its key
    /// dropped. The review marks and the counts stay, as the lead idles while its subagents work.
    Idle,
    /// A Notification the agent view's front end relays for a background session (#174):
    /// agent_needs_input, whose `msg` is Some, writes the text and needs-input with no own part and
    /// no `@cockpit_fg` refresh, and agent_completed, with none, writes no state. With `view` the
    /// pane's view part comes first ([`view_part`]), as the poller owns its state from then on.
    /// `view` is false while `@cockpit_bg_poll` is off, which marks nothing.
    Relayed {
        msg: Option<Msg>,
        view: bool,
    },
    /// A Stop that changes the pane's ◆, `@cockpit_review` (#2112): [`recount_call`], so its
    /// window's, session's and the fleet's sums count the mark. The review-gate plugin's, which
    /// plans it whatever the pane-state plugin plans: after a done it repeats done's tail.
    Recount,
}

/// What a [`Req::Notice`] does with `@panestate_msg`, ahead of the pane's own part (#1330, #1908):
/// sets the notification's text, by [`ask_text`] with a trailing `;` kept by [`semi_esc`],
/// unsets it for an empty one, or keeps it, for a permission_prompt on a pane that already waits
/// with a text, which its PermissionRequest left about 6 s before and which names the tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    Set(String),
    Unset,
    Kept,
}

/// [`Msg`]'s write on `pane`, a tmux command that ends with tmux's `;`, or none. Its set carries
/// -q, so a cut option name loses that set alone and not the state after it (#1450).
fn msg_writes(pane: &str, m: &Msg) -> Vec<String> {
    let mut w: Vec<String> = match m {
        Msg::Set(t) => ["set-option", "-pq", "-t", pane, "@panestate_msg"]
            .map(String::from)
            .into_iter()
            .chain([semi_esc(t.clone())])
            .collect(),
        Msg::Unset => ["set-option", "-pqu", "-t", pane, "@panestate_msg"].map(String::from).into(),
        Msg::Kept => return Vec::new(),
    };
    w.push(";".into());
    w
}

/// The ask a PermissionRequest leaves (#1330, #1403, #1489): who asked, the tool by
/// [`crate::hook::subs::plain_tool`], and the text `@panestate_msg` shows, which the
/// pane-state plugin builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub caller: Caller,
    pub tool: String,
    pub text: String,
}

/// The writes of PermissionRequest's ask on `pane`, each a tmux command that ends with tmux's `;`,
/// ahead of the pane's own part in the one call. The key is the asking agent's id, empty on the
/// main thread, a slash and the tool (#1403), and only a call of that agent ends the ask. An agent
/// whose id the plain rule refuses gives no key (#1487), and the text still names the tool. With no
/// tool the key is unset and the text left as it is, so a notification's text stays. Each set
/// carries -q, so a cut option name loses that set alone and not the state after it (#1450).
fn ask_writes(pane: &str, ask: &Option<Ask>) -> Vec<String> {
    let w = |v: &[&str]| v.iter().map(|s| s.to_string()).chain([";".to_string()]).collect::<Vec<_>>();
    let unkey = w(&["set-option", "-pqu", "-t", pane, "@panestate_ask"]);
    let Some(a) = ask else {
        return unkey;
    };
    let key = match &a.caller {
        Caller::Main => w(&["set-option", "-pq", "-t", pane, "@panestate_ask", &format!("/{}", a.tool)]),
        Caller::Agent(id) => w(&["set-option", "-pq", "-t", pane, "@panestate_ask", &format!("{id}/{}", a.tool)]),
        Caller::Refused => unkey,
    };
    key.into_iter()
        .chain(w(&["set-option", "-pq", "-t", pane, "@panestate_msg", &a.text]))
        .collect()
}

/// Who calls a tool, as a tool event's payload names it by its own `agent_id` (#1403, #1487): the
/// main thread, an agent by its plain id, or an id the plain rule refuses, whose call ends no ask
/// with a key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Caller {
    #[default]
    Main,
    Agent(String),
    Refused,
}

impl Req {
    /// The request a word names, the word agent-state's verb of the same name takes, or none.
    pub fn of(word: &str) -> Option<Req> {
        Some(match word {
            "running" => Req::Running,
            "needs-input" => Req::NeedsInput,
            "error" => Req::Error,
            "done" => Req::Done,
            "off" => Req::Off(None),
            "interrupted" => Req::Interrupted,
            "input-ended" => Req::InputEnded,
            "turn-start" => Req::TurnStart,
            "auto" => Req::Auto,
            "retry" => Req::Retry,
            _ => return None,
        })
    }
}

/// What a SessionEnd does with the pane's folder (#323), by its `reason` and the record
/// `@cockpit_dir_before` holds (`hook::session::record`, private to the hook).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// `clear` or `resume`: a new session follows in the pane at once, and nothing orders this
    /// hook before its first write, so the folder, its name, the record and the account mod's bill
    /// stay, and that session's end puts the folder back.
    Keep,
    /// The record names this folder: the folder and its name the session set go in the call, and
    /// this one comes back after it ([`crate::data::set_workdir`], #2118).
    Back(String),
    /// The record names no folder: the folder and its name go.
    Bare,
    /// No record, `@cockpit_dir_before` unset, as a session begun before #323 leaves, and as a
    /// second SessionEnd finds once the first dropped it: the folder and its name go only when the
    /// folder is the hooks' own, `@cockpit_cwd`, as the hooks write the two together.
    Unrecorded,
}

/// The clauses an ended session drops after [`off_unset`]: the review mark and its queued review's
/// option, the subagent count (#313), the held count (#1561) and the held ids (#1565). An idle
/// body keeps them.
pub fn ended_unset(pane: &str) -> String {
    ["@cockpit_review", "@cockpit_review_queued", "@cockpit_subs"]
        .map(|o| format!(" ; set-option -pqu -t {pane} {o}"))
        .concat()
        + &held_unset(pane)
}

/// The clauses that unset [`HELD`] inside a guarded body: off's and gone's ([`ended_unset`]) and
/// the poller's done ([`Req::Killed`]). Each starts with tmux's ` ; `.
fn held_unset(pane: &str) -> String {
    HELD.map(|o| format!(" ; set-option -pqu -t {pane} {o}")).concat()
}

/// A SessionEnd's folder clauses for `end`, each ending with tmux's `;`, ahead of off's guard, as
/// agent-state off wrote them (#323, #2116, #1817). [`End::Keep`] has none. A record drops
/// `@cockpit_dir` and `@cockpit_folder`, and no record drops them only when `@cockpit_dir` is
/// `@cockpit_cwd`, a test that reads 1 only when whole. Each of the two goes twice with -q in
/// either case ([`crate::data::twice_q`]), as tmux expands an option's name as a format: a cut name
/// failed a plain unset and exited the call 1, and with one -q unset it kept the ended claude's
/// folder while `@cockpit_cwd` still went, so the pane read that folder as set by hand and the next
/// claude recorded and restored it (#2774). Then `@cockpit_cwd`, the record and
/// `@cockpit_claude_pid` go (#2711: a mark left behind would outlive the claude it names), and
/// the account mod's bill and marks with the claude that ends: no hook of the next claude writes
/// them again, and a loaded mark left behind would bill a new claude without the mod. Its draft
/// mark goes too (#2673): a `0` left behind would let auto mode restart a new claude without the
/// mod while it holds text a restart would lose.
fn end_part(pane: &str, end: &End) -> Vec<String> {
    let unset = |o: &str| ["set-option", "-pqu", "-t", pane, o, ";"].map(String::from).to_vec();
    let mut c = match end {
        End::Keep => return Vec::new(),
        End::Back(_) | End::Bare => {
            let folder = crate::data::twice_q(pane, &[("@cockpit_dir", None), ("@cockpit_folder", None)]);
            folder.into_iter().chain([";"]).map(String::from).collect()
        }
        End::Unrecorded => {
            let undo = crate::data::twice_q(pane, &[("@cockpit_dir", None), ("@cockpit_folder", None)]).join(" ");
            [
                "if-shell",
                "-F",
                "-t",
                pane,
                "#{?#{==:#{@cockpit_dir},#{@cockpit_cwd}},1,0}",
                undo.as_str(),
                ";",
            ]
            .map(String::from)
            .to_vec()
        }
    };
    for o in ["@cockpit_cwd", "@cockpit_dir_before", "@cockpit_claude_pid"]
        .into_iter()
        .chain(crate::data::MOD_RECORD)
    {
        c.extend(unset(o));
    }
    c
}

/// The call that sets the count option `opt` of `pane` to `n` only when it differs, or unsets it
/// at 0 only when it is set, as every set redraws, with `more` after the set. It ends with tmux's `;`.
/// Its test reads 1 only when the count already holds, read whole, so a cut test writes. tmux
/// expands the option name as a format, and a cut reads it as "": without -q that set fails and
/// drops `more`, the formats' write and the fleet's sums with it (#2774). So the set carries -q and
/// is tested again after it, and made once more when the count does not hold. One pause cuts one
/// expansion, so a cut set leaves its retest to write, and an uncut one makes no second set. Do not
/// drop the -q or the retest. The -q also hides a pane gone before the call, the hook's own or the
/// request's, which has no count to keep.
fn count(pane: &str, opt: &str, n: u32, more: &str) -> Vec<String> {
    kept(pane, opt, &if n > 0 { n.to_string() } else { String::new() }, more)
}

/// [`count`]'s write for any value, `want`, which an empty one unsets: the held ids (#1565), plain
/// ids `.` apart, which need no quote.
fn kept(pane: &str, opt: &str, want: &str, more: &str) -> Vec<String> {
    let set = if want.is_empty() {
        format!("set-option -pqu -t {pane} {opt}")
    } else {
        format!("set-option -pq -t {pane} {opt} {want}")
    };
    let holds = format!("#{{?#{{==:#{{{opt}}},{want}}},1,0}}");
    let body = format!("{set} ; if -F -t {pane} '{holds}' {{}} {{ {set} }}{more}");
    ["if-shell", "-F", "-t", pane, holds.as_str(), "", body.as_str(), ";"]
        .map(String::from)
        .into()
}

/// The calls after the guarded call of a running that shows a turn under way with no prompt
/// (#1565): a review a held Stop handed over ([`Req::Running`]), a teammate's wake ([`Req::Wake`]),
/// a main turn's start ([`Req::TurnStart`], which may call no tool, #2799) and each tool call
/// ([`Req::PreTool`], [`Req::PostTool`]). The ids a held Stop wrote ([`HELD`])
/// must not outlive it into that turn, where the poller would take a task's kill for the turn's
/// end ([`held_ended`]). The ids alone: a subagent's tool calls run while the count holds its pane
/// against the idle prompt. Outside the guard, as a held pane reads running and the guard refuses
/// it, in the call the hook makes anyway. It starts with tmux's `;`.
fn ids_clear(pane: &str) -> Vec<String> {
    let [_, ids] = HELD;
    let mut c = kept(pane, ids, "", "");
    c.pop();
    std::iter::once(";".to_string()).chain(c).collect()
}

/// The calls ahead of a prompt's guard (#1561): the Stop that ends a turn writes `@cockpit_bg` and
/// `@cockpit_bg_ids` whole, and between the two they say nothing, so a prompt unsets each when set.
/// Outside the guard, as a held pane already reads running and the guard refuses it. Each ends with
/// tmux's `;`.
pub fn bg_clear(pane: &str) -> Vec<String> {
    HELD.iter().flat_map(|o| kept(pane, o, "", "")).collect()
}

/// A Stop's counts on `pane` (#313, #1561): `@cockpit_subs`, the subagents in flight, with the
/// formats' write and the fleet's sums, as the fleet's ✦ counts the subagents, then `@cockpit_bg`,
/// the tasks that hold the pane, which the idle prompt's guard reads, then `@cockpit_bg_ids`,
/// `ids`, which the poller reads ([`held_ended`], #1565). Each ends with tmux's `;`.
fn counts(pane: &str, subs: u32, held: u32, ids: &str) -> Vec<String> {
    let more = format!(" ; {}{}", defs(), fleet_sums(pane));
    let [bg, bg_ids] = HELD;
    count(pane, "@cockpit_subs", subs, &more)
        .into_iter()
        .chain(count(pane, bg, held, ""))
        .chain(kept(pane, bg_ids, ids, ""))
        .collect()
}

/// The calls ahead of done's guard: no task holds the pane, so the counts and the ids are unset
/// when set ([`counts`]). Each ends with tmux's `;`.
pub fn subs_clear(pane: &str) -> Vec<String> {
    counts(pane, 0, 0, "")
}

/// With the env scrub on a hook sees no config dir, so its pane is polled on the default dir's
/// agents (#1429).
pub const SCRUB_MSG: &str =
    "with CLAUDE_CODE_SUBPROCESS_ENV_SCRUB on the hooks see no CLAUDE_CONFIG_DIR so their panes are polled on the default dir";
/// A config dir with a control character is not recorded (#685).
pub const CFG_BAD: &str = "a config dir with a control character is not used: its pane is polled on the default dir";
/// The pane's @cockpit_cfg_unseen for a dir not recorded (#1996).
/// [`crate::poll::ensure`] takes [`CFG_BAD`] back once no pane holds it.
pub const CFG_BAD_MARK: &str = "bad";
/// The pane's @cockpit_cfg_unseen when the scrub hid its dir (#1996).
/// [`crate::poll::ensure`] takes [`SCRUB_MSG`] back once no pane holds it.
pub const SCRUB_MARK: &str = "1";

/// The config dir a hook's own environment names in `CLAUDE_CONFIG_DIR`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Config {
    /// Unset or empty.
    #[default]
    None,
    /// A dir that can be recorded.
    Dir(String),
    /// A dir with a control character, a byte 0x00-0x1F or 0x7F as [`u8::is_ascii_control`] reads
    /// a byte, which would split the sweep's rows, or one that is not UTF-8, which no tmux argument
    /// here can carry (#2401). Not recorded, and CFG_BAD is said.
    Bad,
}

/// What the pane's own part reads from the hook's environment (#2112): the config dir and whether
/// Claude Code's env scrub is on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Own {
    pub config: Config,
    pub scrub: bool,
}

impl Own {
    /// `config` is `CLAUDE_CONFIG_DIR`, and `scrub` `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`, on as lib/hook.sh's
    /// scrub_on reads it: 1, true, yes or on, in any case, with the spaces around it trimmed.
    pub fn from_env(config: Option<&std::ffi::OsStr>, scrub: Option<&std::ffi::OsStr>) -> Own {
        let config = match config.filter(|c| !c.is_empty()).map(|c| c.to_str()) {
            None => Config::None,
            Some(Some(d)) if !d.bytes().any(|b| b.is_ascii_control()) => Config::Dir(d.to_string()),
            Some(_) => Config::Bad,
        };
        let scrub = scrub.and_then(|s| s.to_str()).is_some_and(|s| {
            let s = s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{b}');
            ["1", "true", "yes", "on"].iter().any(|w| s.eq_ignore_ascii_case(w))
        });
        Own { config, scrub }
    }
}

/// The pane's own part (#174, #448, #194, #1429, #1601), agent-state's for a hook of the pane's own
/// session, written outside the guard, so a pane already in the state gets it too. Each clause ends
/// with tmux's `;`:
/// - the agent view's mark unset when set, as the pane runs a plain session again;
/// - when `@cockpit_fg` is unset, the job marks unset, then `@cockpit_fg` set to `now` last, only
///   when all four read empty, so the poller binds the pane to no background job of the same name.
///   Each carries -q: tmux expands an option name as a format, a cut reads it as "", and without -q
///   that set would fail, drop the rest of its body and exit the client 1, the state's mark unread
///   (#810). A cut name, or a cut test, leaves `@cockpit_fg` unset, and [`own_call`]'s refresh
///   makes the same test ([`fg_set`]), so the next hook does it all again. The agent view's unset
///   carries -q too, and its own test retests it at the next hook. The scrub's note has a retest
///   of its own too, but its write and take-back, the poller's own
///   ([`crate::poll`]), carry no -q yet (#2774). The config dir's clauses and
///   `@cockpit_cfg_unseen` have no test of their own: each sets or unsets with -q at every hook;
/// - the config dir recorded with tmux's `;` rule ([`semi_esc`]) and `@cockpit_cfg_any` set, or unset
///   with none, and [`CFG_BAD`] said for a dir that cannot be one;
/// - the scrub's note: [`SCRUB_MSG`] into an empty `@cockpit_poll_err` with the scrub on and no dir,
///   else that message taken back, by the poller's own rules ([`crate::poll`]);
/// - `@cockpit_cfg_unseen`: `1` when the scrub hid the dir, `bad` for a dir not recorded, else unset.
pub fn own_part(pane: &str, config: &Config, scrub: bool, now: u64) -> Vec<String> {
    let unset: String = JOB_MARKS.iter().map(|j| format!("set-option -pqu -t {pane} {j} ; ")).collect();
    let fg = ["#{?#{@cockpit_fg},0,1}".to_string(), format!("{unset}{}", fg_set(pane, now))];
    own_part_with(pane, config, scrub, &unview(pane), &fg)
}

/// The job marks the poller binds a pane with ([`crate::poll`]), which `@cockpit_fg` is set over
/// only when they all read empty ([`fg_set`]).
const JOB_MARKS: [&str; 4] = ["@cockpit_job", "@cockpit_job_name", "@cockpit_job_state", "@cockpit_job_session"];

/// `@cockpit_fg` set to `now` with -q, only when the job marks ([`JOB_MARKS`]) all read empty, as
/// the own part's set when it was unset and [`own_call`]'s refresh with a state change: a cut
/// unset leaves a job mark, a cut test reads "", and either leaves `@cockpit_fg` as it was, so a
/// pane whose job marks a cut kept never gets `@cockpit_fg` over them (#810).
fn fg_set(pane: &str, now: u64) -> String {
    let none: String = JOB_MARKS.iter().map(|j| format!("#{{{j}}}")).collect();
    format!("if -F -t {pane} '#{{?#{{==:{none},}},1,0}}' {{ set-option -pq -t {pane} @cockpit_fg {now} }}")
}

/// The agent view's mark unset, when set: the own part's first clause.
fn unview(pane: &str) -> [String; 2] {
    [
        "#{@cockpit_agentview}".to_string(),
        format!("set-option -pqu -t {pane} @cockpit_agentview"),
    ]
}

/// `@cockpit_fg` unset, when set, so the pane may show a job next (#448): a SessionEnd's and the
/// agent view's. With -q (#2774): tmux expands the option name as a format, and a cut name failed
/// a plain unset, so the client exited 1 and the hook read its whole call as refused, the states
/// sent on their own skipped. A cut now keeps `@cockpit_fg` alone: the poller's scan drops it once
/// the pane runs no agent after a SessionEnd (`Tick::scan`), and the next relay unsets it again.
fn unfg(pane: &str) -> [String; 2] {
    ["#{@cockpit_fg}".to_string(), format!("set-option -pqu -t {pane} @cockpit_fg")]
}

/// The pane's view part (#174, #194, #1429, #1601), for a notification the agent view relays: the
/// agent view's mark set when unset, and `@cockpit_fg` unset when set, as the view shows jobs now
/// whatever session ran in the pane before. Then the config dir's clauses and the scrub's note,
/// the own part's ([`own_part_with`]). Each clause ends with tmux's `;`. The mark's set carries -q,
/// as [`unfg`] does: a cut name keeps the mark unset for the next relay to set, and fails nothing.
fn view_part(pane: &str, own: &Own) -> Vec<String> {
    let view = [
        "#{!=:#{@cockpit_agentview},1}".to_string(),
        format!("set-option -pq -t {pane} @cockpit_agentview 1"),
    ];
    own_part_with(pane, &own.config, own.scrub, &view, &unfg(pane))
}

/// [`own_part`] with `view` and `fg`, the test and the command of its agent-view clause and of its
/// `@cockpit_fg` clause: [`unview`] and the session's set for a hook of a live session,
/// [`unview`] and [`unfg`] for a SessionEnd, and the agent view's for a relay ([`view_part`]).
fn own_part_with(pane: &str, config: &Config, scrub: bool, view: &[String; 2], fg: &[String; 2]) -> Vec<String> {
    let w = |v: &[&str]| v.iter().map(|s| s.to_string()).chain([";".to_string()]).collect::<Vec<_>>();
    let mut c = w(&["if-shell", "-F", "-t", pane, &view[0], &view[1]]);
    c.extend(w(&["if-shell", "-F", "-t", pane, &fg[0], &fg[1]]));
    match config {
        Config::Dir(d) => {
            c.extend(w(&["set-option", "-pq", "-t", pane, "@cockpit_cfg", &semi_esc(d.clone())]));
            c.extend(w(&["set-option", "-gq", "@cockpit_cfg_any", "1"]));
        }
        Config::None => c.extend(w(&["set-option", "-pqu", "-t", pane, "@cockpit_cfg"])),
        Config::Bad => {
            c.extend(w(&["set-option", "-pqu", "-t", pane, "@cockpit_cfg"]));
            c.extend(w(&["set-option", "-gq", "@cockpit_poll_err", CFG_BAD]));
        }
    }
    let hid = scrub && *config == Config::None;
    let (test, write) = if hid {
        (crate::poll::EMPTY.to_string(), crate::poll::err_write(SCRUB_MSG))
    } else {
        (
            crate::poll::equals("@cockpit_poll_err", SCRUB_MSG),
            crate::poll::ERR_UNSET.to_string(),
        )
    };
    c.extend(w(&["if-shell", "-F", "-t", pane, &test, &write]));
    let unseen = match (hid, config) {
        (true, _) => SCRUB_MARK,
        (false, Config::Bad) => CFG_BAD_MARK,
        _ => "",
    };
    c.extend(if unseen.is_empty() {
        w(&["set-option", "-pqu", "-t", pane, "@cockpit_cfg_unseen"])
    } else {
        w(&["set-option", "-pq", "-t", pane, "@cockpit_cfg_unseen", unseen])
    });
    c
}

/// Whether the hook's state for `r` carries the pane's own part: a prompt's, a SubagentStart's, a
/// tool call's, a failed tool's, a PermissionRequest's, a failed turn's, a Stop's done, a
/// SessionStart's off, a SessionEnd's and a Notification's needs-input and idle, whose agent-state
/// lines wrote it before #2112 moved them into this hook (#2400). TeammateIdle's wake writes none, as #2399 ruled (its Q1), and neither does a held Stop,
/// whose line wrote the counts alone, nor the agent view's relay, which writes the view part
/// instead ([`own_call`]). A request writes none whatever it is ([`send`]).
fn owns(r: &Req) -> bool {
    matches!(
        r,
        Req::Prompt
            | Req::SubagentStart
            | Req::PreTool(_)
            | Req::PostTool(..)
            | Req::Asked(_)
            | Req::Failed(_)
            | Req::Stopped
            | Req::Off(_)
            | Req::Ended(..)
            | Req::Notice(_)
            | Req::Idle
    )
}

/// The hook's state call for its own pane (#2112): a PermissionRequest's ask ([`ask_writes`]) or a
/// Notification's text ([`msg_writes`]), then
/// [`own_part`], then [`request_call`] for `r` with `@cockpit_fg` set to `now` inside the guard, as
/// each state change refreshes it, only when the job marks read empty ([`fg_set`]). `now` is the
/// dispatch's second, which a clock before 1970 has already made the verb's error (crate::hook's
/// now), so there is no second to stand in for it. A SessionEnd's [`Req::Ended`] is its own part
/// with `@cockpit_fg` unset when set, then
/// its folder clauses ([`end_part`]), then off's call, with no refresh: the session is over. A
/// relay's [`Req::Relayed`] is its text, then the view part when it marks ([`view_part`]), then
/// needs-input's call for agent_needs_input, with no own part and no refresh, as the poller owns
/// the pane from then on (#174). `mark` is the state write's place among the marked calls of its
/// tmux call ([`mark_clause`], #2719), none for no mark.
pub fn own_call(pane: &str, r: Req, now: u64, own: &Own, mark: Option<usize>) -> Vec<String> {
    let mark = mark.map(|at| Mark { at, held: None });
    if let Req::Ended(e, _) = &r {
        return own_part_with(pane, &own.config, own.scrub, &unview(pane), &unfg(pane))
            .into_iter()
            .chain(end_part(pane, e))
            .chain(call_with(pane, &r, Some(now), "", None))
            .collect();
    }
    if let Req::Relayed { msg, view } = &r {
        let mut c = msg.as_ref().map(|m| msg_writes(pane, m)).unwrap_or_default();
        if *view {
            c.extend(view_part(pane, own));
        }
        if msg.is_some() {
            c.extend(needs_call(pane, Some(now), "", mark));
        } else if c.last().is_some_and(|l| l == ";") {
            c.pop();
        }
        return c;
    }
    let fg = format!(" ; {}", fg_set(pane, now));
    let ask = match &r {
        Req::Asked(a) => ask_writes(pane, a),
        Req::Notice(m) => msg_writes(pane, m),
        _ => Vec::new(),
    };
    ask.into_iter()
        .chain(own_part(pane, &own.config, own.scrub, now))
        .chain(call_with(pane, &r, Some(now), &fg, mark))
        .collect()
}

/// The request `r`'s call for `pane`, with `now` the unix second for needs-input's stamp, none for a
/// clock before 1970. It is agent-state's call for the hook verb of the same name with no payload,
/// byte for byte, which the pin rows hold, for each verb a hook still sends.
/// - running is refused when the pane already reads running, and drops the review mark, as entering
///   running means a turn started. wake lifts done, or no state, to running and keeps the mark.
///   turn-start lifts done, error or no state to running and drops the mark (#2799).
///   Prompt is running after [`bg_clear`]. SubagentStart is running, refused over needs-input that
///   holds an ask's key, as only a call of the agent that asked ends that ask (#1403). PreTool and
///   PostTool are running that ends such an ask only on its key ([`keyed`], [`ask_test`]).
///   Running, wake, turn-start, PreTool and PostTool also unset the held task ids ([`ids_clear`]),
///   as each shows a turn under way (#1565).
/// - needs-input is the poller's call ([`needs_call`]): refused when already waiting, with the
///   stamp. A Notification's Notice is that call too.
/// - A Notification's Idle is off's unset, refused on done, needs-input and error, and while a task
///   that holds the pane runs, `@cockpit_bg` (#1561).
/// - error is refused on error and needs-input, and done on done, needs-input and error (#1331).
///   done first clears the counts ([`subs_clear`]). A Stop's done, Stopped, is done's call, then
///   auto mode's ([`auto_part`]), and a held Stop, Held, is its counts alone, with no guard.
/// - off runs from any state and ends the session: [`off_unset`] and [`ended_unset`].
///   interrupted runs from any state too, with off's idle body, so the marks and counts stay
///   (#1330). input-ended is interrupted's, only over needs-input whose ask's key is the main
///   thread's, `/<tool>` (#1332, #1403).
/// - Every state but needs-input clears the stamp, and every one that leaves a turn or ends it
///   (running, wake, turn-start, off, interrupted, input-ended, idle) drops the ask and its key.
///
/// `mark` is the state write's place among the marked calls of its tmux call ([`mark_clause`],
/// #2719), none for no mark.
pub fn request_call(pane: &str, r: Req, now: Option<u64>, mark: Option<usize>) -> Vec<String> {
    call_with(pane, &r, now, "", mark.map(|at| Mark { at, held: None }))
}

/// The guard of a running that a waiting ask with a key holds back (#1403): over needs-input with
/// an ask's key, `test` decides, else running's own guard.
fn keyed(test: &str) -> String {
    [
        "#{?#{&&:#{==:#{@panestate},needs-input},#{@panestate_ask}},",
        test,
        ",#{!=:#{@panestate},running}}",
    ]
    .concat()
}

/// The test a tool call passes to end a waiting ask with a key (#1403, #1487, #1489). PreToolUse's,
/// with no `tool`, needs the asking agent alone: an ask the person refused fires no hook of its
/// own, and that agent's next call ends it. PostToolUse's needs the agent and the tool. The main
/// thread's agent is empty, and a refused caller's call never passes.
fn ask_test(c: &Caller, tool: Option<&str>) -> String {
    let a = match c {
        Caller::Main => "",
        Caller::Agent(a) => a,
        Caller::Refused => return "0".into(),
    };
    match tool {
        None => ["#{m:", a, "/*,#{@panestate_ask}}"].concat(),
        Some(t) => ["#{==:#{@panestate_ask},", a, "/", t, "}"].concat(),
    }
}

/// [`request_call`] with `more`, clauses that each start with tmux's ` ; `, at the end of its
/// guarded body, before the tail: [`own_call`]'s `@cockpit_fg` refresh, written only with a state
/// change, as agent-state wrote it. NeedsInput, a PermissionRequest's Asked and a Notification's
/// Notice are needs-input's call ([`needs_call`]), with `more` in it. A state set's body has
/// `mark`'s line ([`mark_clause`]), and a call sent again is its guarded call alone ([`resend`]).
fn call_with(pane: &str, r: &Req, now: Option<u64>, more: &str, mark: Option<Mark>) -> Vec<String> {
    let set = |w: &str| format!("set-option -pq -t {pane} @panestate {w}{}", mark_clause(pane, mark));
    let (when, mut body): (String, String) = match r {
        Req::NeedsInput | Req::Asked(_) | Req::Notice(_) | Req::Relayed { msg: Some(_), .. } => {
            return needs_call(pane, now, more, mark);
        }
        Req::Relayed { msg: None, .. } => return Vec::new(),
        Req::Recount => return recount_call(pane),
        Req::Auto => return auto_part(pane, false, Some(TURN_OVER)).split_off(1),
        Req::Retry => return auto_part(pane, false, Some(retry_on().as_str())).split_off(1),
        Req::Held(subs, held, ids) => {
            let mut c = counts(pane, *subs, *held, ids);
            c.pop();
            return c;
        }
        Req::Running | Req::Prompt => ("#{!=:#{@panestate},running}".into(), running(pane, mark)),
        Req::SubagentStart => (keyed("0"), running(pane, mark)),
        Req::PreTool(c) => (keyed(&ask_test(c, None)), running(pane, mark)),
        Req::PostTool(c, t) => (keyed(&ask_test(c, Some(t))), running(pane, mark)),
        Req::Wake => ("#{?#{@panestate},#{==:#{@panestate},done},1}".into(), set("running")),
        Req::TurnStart => (format!("#{{?#{{@panestate}},{TURN_OVER},1}}"), running(pane, mark)),
        Req::Error | Req::Failed(_) => ("#{?#{m/r:^(error|needs-input)$,#{@panestate}},0,1}".into(), set("error")),
        Req::Done | Req::Stopped => (DONE_WHEN.into(), set("done")),
        Req::Killed(ids) => (
            format!("#{{&&:#{{==:#{{@cockpit_bg_ids}},{ids}}},{DONE_WHEN}}}"),
            set("done") + &held_unset(pane),
        ),
        Req::Off(_) | Req::Ended(..) => ("1".into(), off_unset(pane) + &ended_unset(pane)),
        Req::Gone(m) => (
            format!(
                "#{{&&:#{{@panestate}},#{{&&:#{{==:#{{@cockpit_claude_pid}},{m}}},{}}}}}",
                no_agent()
            ),
            off_unset(pane) + &ended_unset(pane) + &format!(" ; set-option -pqu -t {pane} @cockpit_claude_pid"),
        ),
        Req::Idle => (
            "#{?#{||:#{m/r:^(done|needs-input|error)$,#{@panestate}},#{@cockpit_bg}},0,1}".into(),
            off_unset(pane),
        ),
        Req::Interrupted => ("1".into(), off_unset(pane)),
        Req::InputEnded => (
            "#{&&:#{==:#{@panestate},needs-input},#{m:/*,#{@panestate_ask}}}".into(),
            off_unset(pane),
        ),
    };
    body += &since_clear(pane);
    if !matches!(r, Req::Error | Req::Failed(_) | Req::Done | Req::Stopped | Req::Killed(_)) {
        body += &ask_unset(pane);
    }
    body += more;
    let mut body = format!("{}{}", quoted(&body), tail(pane));
    if matches!(r, Req::Killed(_)) {
        // Stopped's auto mode, last as there, but inside the guard, as the done may be refused
        body += &quoted(&format!(" ; if -F -t {pane} '{AUTO_ON}' {{ {} }}", auto_run(pane, false)));
    }
    if let Some(held) = mark.and_then(|m| m.held) {
        return resend(pane, &when, held, &body);
    }
    let call = match r {
        Req::Gone(_) | Req::Killed(_) => guard_whole(pane, &when, &body),
        _ => guard(pane, &when, &body),
    };
    match r {
        Req::Done => subs_clear(pane).into_iter().chain(call).collect(),
        Req::Prompt => bg_clear(pane).into_iter().chain(call).collect(),
        // SubagentStart stays out: a teammate beside a held shell fires it too, and unsetting the
        // ids there would leave the pane on running once that shell is stopped (#1565).
        Req::Running | Req::Wake | Req::TurnStart | Req::PreTool(_) | Req::PostTool(..) => {
            call.into_iter().chain(ids_clear(pane)).collect()
        }
        Req::Failed(limit) => call.into_iter().chain(auto_part(pane, *limit, None)).collect(),
        Req::Stopped => subs_clear(pane)
            .into_iter()
            .chain(call)
            .chain(auto_part(pane, false, None))
            .collect(),
        Req::Off(Some(b)) | Req::Ended(_, Some(b)) => call.into_iter().chain([";".into()]).chain(buffer_drop(pane, "1", b)).collect(),
        Req::Gone(_) => {
            let b = crate::hook::queued(pane);
            let test = format!("#{{?#{{==:#{{&&:{when},#{{==:#{{@cockpit_review_queued}},{b}}}}},1}},1,0}}");
            buffer_drop(pane, &test, &b).into_iter().chain([";".into()]).chain(call).collect()
        }
        _ => call,
    }
}

/// Auto mode at the end of a turn of the pane's own claude (#1604): while `@cockpit_switch` is
/// set, tmux runs `account-auto` for the pane, with `limit` when the turn failed on its rate
/// limit, and cockpit-tui's `accounts auto` reads whether it is auto and whether the pane's account
/// is closed. Last in the call, after the guard: tmux runs a command list in order, and the guard
/// puts its commands right after itself, so the state it reads is this call's. `run-shell -b`
/// starts it apart from claude, and returns at once. The list starts with tmux's `;`. With
/// `gate`, a request's, it also runs only while that format reads true, tested in the same
/// if-shell: no guard of a state write comes before it there. [`Req::Auto`]'s is [`TURN_OVER`]
/// (#2806), and [`Req::Retry`]'s is [`retry_on`] (#2673).
fn auto_part(pane: &str, limit: bool, gate: Option<&str>) -> Vec<String> {
    let run = auto_run(pane, limit);
    let on = match gate {
        Some(g) => format!("#{{&&:#{{@cockpit_switch}},#{{&&:#{{@cockpit_state_cmd}},{g}}}}}"),
        None => AUTO_ON.to_string(),
    };
    [";", "if-shell", "-F", "-t", pane, on.as_str(), run.as_str()]
        .map(String::from)
        .into()
}

/// #2673: [`Req::Retry`]'s gate ([`auto_part`]): the pane's turn is over ([`TURN_OVER`]), and its
/// spent mark names its own claude ([`crate::data::SPENT_MINE`]), so auto mode left this claude as
/// spent, and no other mark or claude starts a run.
fn retry_on() -> String {
    format!("#{{&&:{TURN_OVER},{}}}", crate::data::SPENT_MINE)
}

/// Whether auto mode is on for a pane: `@cockpit_switch` and `@cockpit_state_cmd` set
/// ([`auto_part`]).
const AUTO_ON: &str = "#{&&:#{@cockpit_switch},#{@cockpit_state_cmd}}";

/// Auto mode's run of `account-auto` for `pane`, with `limit` when the turn failed on its rate
/// limit ([`auto_part`]).
fn auto_run(pane: &str, limit: bool) -> String {
    format!(
        "run-shell -b \"exec #{{@cockpit_state_cmd}} account-auto {pane}{}\"",
        if limit { " limit" } else { "" }
    )
}

/// Done's guard: refused on done, needs-input and error (#1331).
const DONE_WHEN: &str = "#{?#{m/r:^(done|needs-input|error)$,#{@panestate}},0,1}";

/// #2806: a pane whose turn is over, done or error, as a tmux format: turn-start's lift, auto's
/// test ([`auto_part`]) and auto mode's restart ([`crate::data::when_no_draft`]) read it.
pub(crate) const TURN_OVER: &str = "#{m/r:^(done|error)$,#{@panestate}}";

/// The delete of `name`, the buffer a review queued for `pane` waits in, when the format `when`
/// reads true: `1` after off's call unset its option (#2112), and ahead of gone's call its own
/// test with the option still naming the buffer (#2711). It runs in an `if` body of its own: a
/// buffer the user deleted fails the command, and tmux drops the rest of the failing command's
/// list, which here is the body alone, so the writes around it in the call still run.
fn buffer_drop(pane: &str, when: &str, name: &str) -> Vec<String> {
    let drop = format!("delete-buffer -b {name}");
    ["if-shell", "-F", "-t", pane, when, drop.as_str()].map(String::from).into()
}

/// Running's body: the state set, and the review mark dropped, as entering running means a turn
/// started. `mark`'s line follows the set ([`mark_clause`]).
fn running(pane: &str, mark: Option<Mark>) -> String {
    let m = mark_clause(pane, mark);
    format!("set-option -pq -t {pane} @panestate running{m} ; set-option -pqu -t {pane} @cockpit_review")
}

/// Whether a request may write: the launch gate ([`acts`], #1992), asked only when the call comes
/// from the pane's own process (`own`, TMUX_PANE is the pane), as agent-state asks it. A call for
/// another pane asks nothing. `launch` is the walk, a function for the test.
fn gated(own: bool, launch: impl FnOnce() -> Launch) -> Result<bool, String> {
    if !own {
        return Ok(true);
    }
    acts(launch())
}

/// What a request did.
#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    /// tmux took its call. A guard that refused the transition inside it is no failure.
    Written,
    /// The launch gate found a nested claude, so nothing was written.
    Nested,
}

/// The request `r` for `pane`: the gate ([`gated`]), then [`send`]: the walk's words when it
/// cannot read a process, and tmux's when it refuses the call or gives no answer.
pub fn request(pane: &str, r: Req) -> Result<Sent, String> {
    let own = std::env::var_os("TMUX_PANE").is_some_and(|p| p == pane);
    if !gated(own, crate::data::launch)? {
        return Ok(Sent::Nested);
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
    send(pane, r, now)?;
    Ok(Sent::Written)
}

/// [`request_call`] for `pane` sent, under `TMUX_WAIT` and `COCKPIT_READONLY`, with tmux's words
/// when it refuses the call or gives no answer, by [`send_with`]: a request's ([`request()`]). The
/// hook's dispatcher sends the pane-state plugin's state with the pane writes before it (#2112).
pub fn send(pane: &str, r: Req, now: Option<u64>) -> Result<(), String> {
    send_with(pane, &[], vec![r], now, None)?.map_or(Ok(()), Err)
}

/// The pane writes `writes`, each a tmux command, then [`request_call`] for each state of `rs` on
/// `pane` that is not sent [`alone`], in their order, as one tmux call (#2398, #2112), sent as
/// [`send`] sends a request, then each state sent alone as a tmux call of its own, in order. With
/// `own`, the hook's pane is its own, with the dispatch's second, and a state that [`owns`] the
/// pane's own part is [`own_call`]'s. A write tmux refuses ends the list there. Each set and unset
/// of the sums ([`put`]) carries -q, so tmux refuses none of them for a pane gone since the event: a
/// state that sets `@panestate` says the pane is gone by its mark ([`settle`], #810), and one with
/// no mark (off, interrupted, input-ended, idle, a held Stop, a relayed agent_completed with no
/// text) writes nothing and usually says
/// nothing. Its plain -pu ([`off_unset`]) carries no -q, and with a client on another
/// pane tmux can still say "no such pane" there. Nothing to send
/// makes no call. When the first call fails, its words are the error, and no state sent alone is
/// sent. Each state that sets
/// `@panestate` ([`sets`]) carries a mark, its place in the call, which [`settle`] reads (#2719).
/// A write the marks say may not have landed ends nothing: the states sent alone still go, and the
/// first such [`Report`] comes back once they are sent.
pub fn send_with(pane: &str, writes: &[Vec<String>], rs: Vec<Req>, now: Option<u64>, own: Option<(&Own, u64)>) -> Result<Report, String> {
    let (lone, rs): (Vec<Req>, Vec<Req>) = rs.into_iter().partition(alone);
    let mut argv: Vec<String> = Vec::new();
    for w in writes {
        if !argv.is_empty() {
            argv.push(";".into());
        }
        argv.extend(w.iter().cloned());
    }
    let mut marked: Vec<Req> = Vec::new();
    for r in rs {
        let mark = sets(&r).map(|_| marked.len());
        if mark.is_some() {
            marked.push(r.clone());
        }
        let call = match own.filter(|_| owns(&r) || matches!(r, Req::Relayed { .. })) {
            Some((o, at)) => own_call(pane, r, at, o, mark),
            None => request_call(pane, r, now, mark),
        };
        if !argv.is_empty() && !call.is_empty() {
            argv.push(";".into());
        }
        argv.extend(call);
    }
    let mut report: Report = None;
    if !argv.is_empty() {
        let said = sent(&argv)?;
        for (at, r) in marked.iter().enumerate() {
            if let Some(why) = settle(pane, r, now, &said, at) {
                report.get_or_insert(why);
            }
        }
    }
    for r in lone {
        let mark = sets(&r).map(|_| 0);
        let said = sent(&request_call(pane, r.clone(), now, mark))?;
        if let Some(why) = settle(pane, &r, now, &said, 0) {
            report = report.or(Some(why));
        }
    }
    Ok(report)
}

/// The state word `r`'s guarded call sets on `@panestate`, which its mark is read against (#2719):
/// running, error, done or needs-input. None for the states that unset it (off, a session's end,
/// idle, interrupted, input-ended and gone, whose `-pu` with no `-q` fails the call on a cut) and
/// for those that set no state (a recount, a held Stop's counts, a relay with no text).
fn sets(r: &Req) -> Option<&'static str> {
    match r {
        Req::NeedsInput | Req::Asked(_) | Req::Notice(_) | Req::Relayed { msg: Some(_), .. } => Some("needs-input"),
        Req::Running | Req::Prompt | Req::SubagentStart | Req::PreTool(_) | Req::PostTool(..) | Req::Wake | Req::TurnStart => {
            Some("running")
        }
        Req::Error | Req::Failed(_) => Some("error"),
        Req::Done | Req::Stopped => Some("done"),
        _ => None,
    }
}

/// The `at`th mark in `said`, tmux's answer to a state write ([`mark_clause`]): the state it
/// shows, whether the mark is whole, its last field the server's pid, and whether its pane id is
/// `pane`'s, by [`crate::data::pane_answer`]'s rule. A mark the format time
/// limit cut whole prints an empty line, and no other command of a state call prints one on a clean
/// run, so with no such mark an empty line is a cut mark that shows no state. Each of these was
/// checked to print nothing:
/// - the plugins' pane writes, set-option and if-shell
/// - session.rs's `run-shell -C` of `@cockpit_layout_bump`, a set-option and a
///   `run-shell -b -d 1` (cockpit.tmux's `ls_bump`)
/// - the own part, the ask's and the text's writes, the counts' clears and the tail's sums,
///   set-option and if-shell
/// - auto mode's `run-shell -b`
/// - the tail's `run-shell -C` of the boards' `wait-for -S` list
///
/// None when the call printed neither, as a guard that refused prints nothing. In a call with two
/// marks, one refused and one cut whole, the refused one reads as cut too.
fn mark_of(said: &str, at: usize, pane: &str) -> Option<(String, bool, bool)> {
    let head = format!("{MARK}{at}:");
    let Some(rest) = said.lines().find_map(|l| l.strip_prefix(head.as_str())) else {
        return said.lines().any(str::is_empty).then(|| (String::new(), false, true));
    };
    let (rest, pid) = rest.rsplit_once(':').unwrap_or((rest, ""));
    let (state, id) = rest.rsplit_once(':').unwrap_or((rest, ""));
    let whole = !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit());
    Some((state.to_string(), whole, crate::data::pane_answer(pane, id).is_some()))
}

/// Whether a mark ([`mark_of`]) is whole with another pane id than its own: an empty one, as
/// display-message prints for a pane that is gone ([`mark_clause`]).
fn pane_gone(mark: &Option<(String, bool, bool)>) -> bool {
    matches!(mark, Some((_, true, false)))
}

/// The state write of `r` on `pane` checked by its mark in `said`, its place `at` (#2719). No
/// mark: the guard refused, and that is done. A whole mark with the state `r` sets: done. Any
/// other mark, a state the set did not leave or a mark tmux's format time limit cut, is a cut: it
/// writes one line in the log ([`crate::data::cut_line`], `state write`) and sends the guarded
/// call alone again ([`resend`]), never the pane writes, the own part or the rest of the list,
/// under a test that also needs `@panestate` to hold what the mark showed, so a newer hook's
/// write of a different state stays ([`resend`]). A set that did land and only lost its mark is
/// refused by its own guard, which never passes over the state it sets. A cut mark that shows no
/// state cannot tell whether the set landed: two cuts in one call, or a mark cut whole, which is
/// the verb's error, a false alarm when only the mark was cut, and is not sent again. Up to
/// [`crate::data::READ_TRIES`] calls in all, and a cut on the last one is the error. A mark whose
/// state is neither empty nor a word a state write leaves is the error at once, as it never goes
/// into a guard's format. A resend tmux refuses or does not answer is the error too, and like the
/// others it ends no list ([`Report`]). A whole mark with no pane id, a recount's too, says the pane
/// is gone ([`pane_gone`]), and nothing is sent again (#810).
fn settle(pane: &str, r: &Req, now: Option<u64>, said: &str, at: usize) -> Report {
    let tries = crate::data::READ_TRIES;
    let mut seen = mark_of(said, at, pane);
    for n in 1..=tries {
        if pane_gone(&seen) {
            return Some(crate::data::no_pane(pane));
        }
        let want = sets(r)?;
        let shown = match seen {
            None => return None,
            Some((s, true, _)) if s == want => return None,
            Some((s, false, _)) if s.is_empty() => {
                return Some(format!(
                    "tmux cut the state write of {pane} and its report, so it may not have landed"
                ));
            }
            Some((s, _, _)) => s,
        };
        if !["", "running", "needs-input", "done", "error"].contains(&shown.as_str()) {
            return Some(format!(
                "the state write of {pane} found @panestate holding {shown:?}, which no state write leaves"
            ));
        }
        crate::data::cut_line("state write", Some(pane), n);
        if n == tries {
            return Some(format!("tmux cut the state write of {pane} {tries} times"));
        }
        let mark = Some(Mark {
            at: 0,
            held: Some(shown.as_str()),
        });
        // the first call's body already refreshed the own part's @cockpit_fg, so the resend has no more
        match sent(&call_with(pane, r, now, "", mark)) {
            Ok(said) => seen = mark_of(&said, 0, pane),
            Err(e) => return Some(e),
        }
    }
    None
}

/// What [`settle`] says of a state write that tmux took (#2719): none when it landed or was
/// refused, else why it may not have, a resend tmux refused or did not answer among them. Unlike a
/// first call tmux refused or did not answer, it ends no list:
/// [`send_with`] sends the calls after it and gives the first such word back at the end, and the
/// hook runs its put-back and poller start before it says it.
pub type Report = Option<String>;

/// Whether the state `r` goes as a tmux call of its own after the dispatch's first ([`send_with`]):
/// [`Req::Recount`], and [`Req::Running`], a Stop's after its done when the review-gate plugin
/// hands a review over (#2112). Each call ends in [`tail`], as every state's call does, and two
/// tails in one command pass the 16384 bytes tmux's client takes (`MAX_IMSGSIZE`). Each reads what
/// the first call wrote, the recount the states and running the done it guards on, so it comes
/// after it.
pub fn alone(r: &Req) -> bool {
    matches!(r, Req::Recount | Req::Running)
}

/// One tmux call of [`send_with`]'s: what tmux printed, its state writes' marks among it
/// ([`settle`], #2719), or tmux's words when it refuses the call, and when it does not answer
/// that the write may still land ([`crate::data::WriteError`]).
fn sent(argv: &[String]) -> Result<String, String> {
    tmux_write_said(&argv.iter().map(String::as_str).collect::<Vec<_>>())
        .map_err(|e| e.refused_as(|said| format!("tmux refused the call: {said}")))
}

/// A request's exit for what it did: 0 when tmux took its call, 4 when a nested claude asked and
/// nothing was written, which agent-state says nowhere, and 1 for a failure, whose words [`main`]
/// puts on stderr.
fn exit_of(r: &Result<Sent, String>) -> i32 {
    match r {
        Ok(Sent::Written) => 0,
        Ok(Sent::Nested) => 4,
        Err(_) => 1,
    }
}

/// The most bytes one batch of a sweep holds: a clause that would bring it to this starts the next.
/// tmux's client refuses a command whose words pass 16384 bytes (`MAX_IMSGSIZE`), and the
/// formats' write alone takes about 2.5 KB of a batch (#222).
const BATCH_MAX: usize = 12_000;

/// How long a sweep with a seq waits before it reads whether a newer event superseded it (#258).
const SWEEP_PAUSE: Duration = Duration::from_millis(200);

/// `clauses` joined into batches of fewer than [`BATCH_MAX`] bytes, in order. A clause longer than
/// that goes alone.
fn batches(clauses: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut b = String::new();
    for c in clauses {
        if !b.is_empty() && b.len() + c.len() >= BATCH_MAX {
            out.push(std::mem::take(&mut b));
        }
        b += c;
    }
    if !b.is_empty() {
        out.push(b);
    }
    out
}

/// The window list's format for a sweep with `seq`: each window's id only while
/// `@cockpit_sweep_seq` still holds that seq, so a sweep a newer event superseded lists none, in
/// the same call. A seq that is not all digits is none, and every window is listed.
fn window_format(seq: Option<&str>) -> String {
    match seq.filter(|s| all_digits(s)) {
        Some(s) => format!("#{{?#{{==:#{{@cockpit_sweep_seq}},{s}}},#{{window_id}},}}"),
        None => "#{window_id}".to_string(),
    }
}

/// #2711: the call that ends the state of `pane`, whose `@cockpit_claude_pid` is `mark`, when that
/// claude is gone with no SessionEnd, as after a crash or a SessionEnd hook that was killed: the
/// pane runs no agent now ([`runs_agent`] of `glob`, its [`GLOB_FIELD`], and `cmd`, its command),
/// and the mark, `pid:start` as SessionStart writes it, names no process under `root`, or one with
/// another start time, as a pid the kernel handed on ([`mark_gone`]). A dead mark alone says
/// nothing: the mark outlives a claude that exits clean, so a `claude agents` run after it in the
/// same pane, or a claude whose SessionStart was lost, runs under the old one. The call is off's
/// ([`Req::Gone`]) with the sums, and its guard tests the mark and the agent again in the server,
/// so a new claude's SessionStart, which wrote its own mark meanwhile, or an agent that started
/// meanwhile, keeps its state. None for a pane that runs an agent, a live mark, a stat that cannot
/// be read for another reason, and a mark that is not two runs of digits.
pub fn gone(root: &Path, pane: &str, mark: &str, glob: &str, cmd: &str) -> Option<Vec<String>> {
    (!runs_agent(glob, cmd) && mark_gone(root, mark)).then(|| call_with(pane, &Req::Gone(mark.into()), None, "", None))
}

/// #1565: the call that ends the hold of `pane` when each task it holds for was killed, which fires
/// no hook, and the lines the poller logs. `ids` is its `@cockpit_bg_ids`, which are plain ids
/// ([`crate::hook::subs::plain`]) `.` apart, as only those go into a format, and `notes` its
/// transcript's task notifications as (task id, status), which the poller's scan read
/// ([`crate::data::transcript::task_notes`]) for a pane with ids. They must name every id killed:
/// then the call is [`Req::Killed`]'s, whose guard reads the ids again in the server. No call while
/// any id has no such line, and none for no ids, which leaves a pane whose held Stop listed a
/// subagent, a workflow or a task of an unknown type as it was ([`crate::hook::subs::Held`]).
/// Killed says the task ended, not who ended it: a stop in /tasks and a kill of Claude Code's own
/// write the same status. The lines are one per notification of another status for a held id with
/// no killed one: the pane stays running, and the poller logs it.
pub fn held_ended(pane: &str, ids: &str, notes: &[(String, String)]) -> (Option<Vec<String>>, Vec<String>) {
    use crate::hook::subs::plain;
    let killed = |i: &str| notes.iter().any(|(n, s)| n == i && s == "killed");
    let held = |n: &str| plain(n) && ids.split('.').any(|i| i == n);
    let odd = notes
        .iter()
        .filter(|(n, _)| held(n) && !killed(n))
        .map(|(n, s)| {
            let s = if plain(s) { s.as_str() } else { "that is not plain" };
            format!("{pane}: held task {n} has status {s}, which ends no hold")
        })
        .collect();
    let each = ids.split('.').all(|i| plain(i) && killed(i));
    (each.then(|| call_with(pane, &Req::Killed(ids.into()), None, "", None)), odd)
}

/// The heal (#2711): [`gone`]'s call for each pane with a state and a mark whose claude is gone
/// and that runs no agent, from one pane list. The sweep runs it, and so does the hook's dispatcher
/// at a turn's edge that woke no poller (crate::hook::dispatch). A pane whose own pid has no entry under the
/// proc root is left alone: that proc, as a hook's in a container, cannot see the pane's processes. The list or
/// each call that tmux refused or gave no answer to, in its words.
pub fn heal() -> Vec<String> {
    // tmux expands a -f filter apart from the row, and one its format time limit cut reads false: the pane is left
    // out of this list and the next heal sends its call. A row cut short can send gone's call, but its guard
    // clears only on a test that reads 1 whole in the server (guard_whole), so a cut never clears.
    let marked = "#{&&:#{@panestate},#{@cockpit_claude_pid}}";
    let row = format!("#{{pane_id}} {GLOB_FIELD} #{{pane_pid}} #{{@cockpit_claude_pid}} #{{pane_current_command}}");
    let l = match tmux_said(&["list-panes", "-a", "-f", marked, "-F", &row]) {
        Ok(l) => l,
        Err(e) => return vec![format!("tmux refused a call: list-panes: {e}")],
    };
    let root = proc_root();
    let mut refused = Vec::new();
    let rows = l.lines().map(|r| r.splitn(5, ' ').collect::<Vec<_>>());
    for c in rows.filter_map(|f| match f[..] {
        [p, g, pid, m, cmd] if root.join(pid).exists() => gone(&root, p, m, g, cmd),
        _ => None,
    }) {
        if let Err(e) = tmux_write_said(&c.iter().map(String::as_str).collect::<Vec<_>>()) {
            refused.push(e.refused_as(|said| format!("tmux refused a call: {said}")));
        }
    }
    refused
}

/// What a sweep did.
#[derive(Debug, PartialEq, Eq)]
pub enum Swept {
    /// It walked, and tmux took every batch.
    Walked,
    /// It walked, and tmux refused these calls, or gave no answer to them, each line as said.
    Refused(Vec<String>),
    /// It walked nothing: no server, no window, or a newer event's seq.
    Nothing,
}

/// The sweep: first the [`heal`], then the formats' write, every window's sums, every session's and the
/// fleet's, in batches under [`BATCH_MAX`], each one `if-shell -F 1` call. tmux's hooks run it for what moves
/// or ends panes with no transition (cockpit.tmux), and the load runs it with no seq. With a seq of
/// digits it waits [`SWEEP_PAUSE`] first and walks only if no newer event bumped
/// `@cockpit_sweep_seq` meanwhile, so the newest one of a burst walks, after the last event. A
/// window list tmux fails is no server, and walks nothing. One that tmux gives no answer to
/// within `TMUX_WAIT` is refused, so the sweep says it, and a batch it gives no answer to may
/// still land, which the sweep says instead ([`crate::data::WriteError`]). Each batch is sent even after one is
/// refused. No lock: a sweep that dies leaves the counts stale until the next event, never stuck.
/// A session id goes quoted, as tmux's parser leaves `$<digit>` alone today and the id need not
/// rely on it.
pub fn sweep(seq: Option<&str>) -> Swept {
    if seq.is_some_and(all_digits) {
        std::thread::sleep(SWEEP_PAUSE);
    }
    let listed = match tmux_said(&["list-windows", "-a", "-F", &window_format(seq)]) {
        Ok(l) => l,
        Err(TmuxError::NoAnswer) => return Swept::Refused(vec![format!("tmux refused a call: list-windows: {}", TmuxError::NoAnswer)]),
        Err(TmuxError::Failed(_) | TmuxError::Unreachable) => return Swept::Nothing,
    };
    let windows: Vec<&str> = listed.split_whitespace().collect();
    let Some(last) = windows.last() else {
        return Swept::Nothing;
    };
    let mut refused = heal();
    let mut clauses = vec![format!(" ; {}", defs())];
    clauses.extend(windows.iter().map(|&w| win_sums(w)));
    match tmux_said(&["list-sessions", "-F", "#{session_id}"]) {
        Ok(s) => clauses.extend(s.split_whitespace().map(|s| sess_sums(&format!("'{s}'")))),
        Err(e) => refused.push(format!("tmux refused a call: list-sessions: {e}")),
    }
    clauses.push(fleet_sums(last));
    for b in batches(&clauses) {
        if let Err(e) = tmux_write_said(&["if-shell", "-F", "1", &b[" ; ".len()..]]) {
            refused.push(e.refused_as(|said| format!("tmux refused a call: {said}")));
        }
    }
    if refused.is_empty() {
        Swept::Walked
    } else {
        Swept::Refused(refused)
    }
}

/// `cockpit-tui state recount %N | state sweep [SEQ] | state <verb> %N`, scripts/agent-state's
/// recount, sweep and request. recount exits 0 when tmux took its call and 1 when not, its words
/// on stderr. sweep exits 0 when it walked and tmux took every batch, 1 when it walked and a call
/// failed, each on stderr, and 3 when it walked nothing. Only a sweep that walked makes sure the
/// pollers run ([`crate::poll::ensure`]), so a burst of events starts one. A request exits 0
/// when tmux took its call, 4 when the launch gate found a nested claude and nothing was written,
/// and 1 with why on stderr when the gate could not read a process or tmux refused the call or gave
/// no answer.
pub fn main(args: &[String]) -> i32 {
    if let [v, pane] = args
        && is_pane_id(pane)
        && let Some(r) = Req::of(v)
    {
        let res = request(pane, r);
        if let Err(e) = &res {
            out::err_line(format_args!("cockpit-tui state {v}: {e}"));
        }
        return exit_of(&res);
    }
    match args {
        [v, pane] if v == "recount" && is_pane_id(pane) => match recount(pane) {
            Ok(()) => 0,
            Err(e) => {
                out::err_line(format_args!("cockpit-tui state recount: {e}"));
                1
            }
        },
        [v, seq @ ..] if v == "sweep" && seq.len() <= 1 => match sweep(seq.first().map(String::as_str)) {
            Swept::Walked => {
                crate::poll::ensure();
                0
            }
            Swept::Refused(said) => {
                for e in said {
                    out::err_line(format_args!("cockpit-tui state sweep: {e}"));
                }
                crate::poll::ensure();
                1
            }
            Swept::Nothing => 3,
        },
        _ => {
            out::err_line(
                "usage: cockpit-tui state recount %N | state sweep [SEQ] | state running|needs-input|error|done|off|interrupted|input-ended|turn-start|auto|retry %N",
            );
            2
        }
    }
}

/// The poller's write of `st` on `pane`, with its ask for NeedsInput: the ask in a call of its
/// own after a read of what the pane holds, so an unchanged ask writes nothing, then [`write()`]. A
/// read of the ask that fails writes no ask, as nothing says what the pane holds, and comes back as
/// the error after the state's write, for the tick to say (#2112).
pub fn poll(pane: &str, st: State, ask: Option<&str>) -> Result<(), TmuxError> {
    let mut read = Ok(());
    if st == State::NeedsInput
        && let Some(ask) = ask
    {
        match tmux_said(&["show-option", "-pqv", "-t", pane, "@panestate_msg"]) {
            Ok(have) => {
                if let Some(c) = ask_call(pane, have.trim_end_matches('\n'), ask) {
                    tmux_set(&c.iter().map(String::as_str).collect::<Vec<_>>());
                }
            }
            Err(e) => read = Err(e),
        }
    }
    write(pane, st);
    read
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2719: a state write sent again is its guarded call alone, [`guard_whole`]'s, with an else
    /// body at both levels that only shows a mark ([`cut_else`]), so a test the format time limit
    /// cuts writes nothing and is sent again. [`guard`]'s else body runs the write on a cut test,
    /// which is right for a due write only.
    #[test]
    fn a_resend_s_else_writes_nothing_at_either_level() {
        let r = Req::PostTool(Caller::Main, "Bash".into());
        // the body as the first send's guard() holds it, in its inner if's double quotes
        let first = call_with("%3", &r, None, "", Some(Mark { at: 0, held: None }));
        let (_, body) = first[6].rsplit_once("' '' \"").expect("guard()'s inner if");
        let body = body.strip_suffix('"').expect("the body's closing quote");
        assert!(
            body.starts_with("set-option -pq -t %3 @panestate running ; display-message -p"),
            "{body}"
        );
        let c = call_with("%3", &r, None, "", Some(Mark { at: 0, held: Some("done") }));
        let when = keyed(&ask_test(&Caller::Main, Some("Bash")));
        let test = format!("#{{&&:#{{==:#{{@panestate}},done}},{when}}}");
        let (whole, e) = (guard_whole("%3", &test, body), cut_else("%3", &test));
        assert_eq!(c.len(), 7, "an if-shell with an else body: {c:?}");
        assert_eq!((&c[..5], &c[6]), (&whole[..5], &e));
        assert_eq!(c[5], format!("{} \"{}\"", whole[5], quoted(&e)));
        assert!(!e.contains("set-option") && e.contains("display-message -p"), "{e}");
        // with no pid, the else's mark can never read as a whole one (mark_of)
        assert!(!e.contains("#{pid}"), "{e}");
    }

    /// #810: a mark is read by its last two fields: the pid makes it whole, and a whole mark with
    /// another pane id than its own, the empty one display-message prints for a pane that is gone,
    /// says the pane is gone. A mark with no pid, cut or a resend's else, never does.
    #[test]
    fn a_whole_mark_with_no_pane_id_says_the_pane_is_gone() {
        let m = |s: &str| mark_of(s, 0, "%3");
        assert_eq!(m("cockpit-mark:0:running:%3:42\n"), Some(("running".into(), true, true)));
        assert_eq!(m("cockpit-mark:0:::42\n"), Some((String::new(), true, false)));
        assert_eq!(m("cockpit-mark:0:running:\n"), Some(("running".into(), false, false)));
        assert_eq!(m("\n"), Some((String::new(), false, true)));
        // cut after its pane id: the id but no pid, so not whole, and no gone pane either
        assert_eq!(m("cockpit-mark:0:running:%3:\n"), Some(("running".into(), false, true)));
        assert!(pane_gone(&m("cockpit-mark:0:::42\n")) && pane_gone(&m("cockpit-mark:0:running:%4:42\n")));
        assert!(!pane_gone(&m("cockpit-mark:0:running:\n")) && !pane_gone(&m("cockpit-mark:0:running:%3:42\n")));
        assert!(!pane_gone(&m("cockpit-mark:0:running:%3:\n")) && !pane_gone(&m("cockpit-mark:0:running:%4:\n")));
        // a gone pane is said at once, a recount's mark too, and nothing is sent again
        let no = Some("tmux has no pane %3".to_string());
        assert_eq!(settle("%3", &Req::Running, None, "cockpit-mark:0:::42\n", 0), no);
        assert_eq!(settle("%3", &Req::Recount, None, "cockpit-mark:0:::42\n", 0), no);
        assert_eq!(settle("%3", &Req::Recount, None, "cockpit-mark:0::%3:42\n", 0), None);
    }

    /// #2719: the mark adds under 100 bytes to a state call, and the largest marked call a hook
    /// sends for its own pane stays under 12400 bytes. A Stop's is the largest, with each Stop
    /// count's retest (#2774), each sum's -q (#810) and the held ids' unset (#1565). The bound
    /// leaves room for the pane writes before it under the 16364 argv bytes tmux 3.8's client
    /// takes: `MAX_IMSGSIZE`, 16384, less the 16-byte imsg header and the 4-byte
    /// msg_command, each word counted with its NUL. A held Stop with the most ids, 16 of 81 bytes,
    /// and the poller's done over them stay under it too (#1565).
    #[test]
    fn a_marked_state_call_leaves_room_under_tmux_s_limit() {
        let size = |c: &[String]| c.iter().map(|w| w.len() + 1).sum::<usize>();
        let own = Own::default();
        let reqs = [
            Req::Prompt,
            Req::PreTool(Caller::Main),
            Req::PostTool(Caller::Main, "Bash".into()),
            Req::Failed(true),
            Req::Stopped,
            Req::Asked(None),
        ];
        for r in reqs {
            let (with, without) = (
                own_call("%3", r.clone(), 7, &own, Some(0)),
                own_call("%3", r.clone(), 7, &own, None),
            );
            assert!(size(&with) - size(&without) < 100, "{r:?}: {} over {}", size(&with), size(&without));
            assert!(size(&with) < 12_400, "{r:?}: {} bytes", size(&with));
        }
        for r in [Req::Running, Req::Wake, Req::TurnStart, Req::Done, Req::Error, Req::NeedsInput] {
            let c = request_call("%3", r.clone(), Some(7), Some(0));
            assert!(size(&c) < 12_400, "{r:?}: {} bytes", size(&c));
        }
        let ids = (0..crate::hook::subs::IDS_MAX)
            .map(|i| format!("{i:0>w$}", w = crate::hook::subs::ID_MAX))
            .collect::<Vec<_>>()
            .join(".");
        let held = own_call("%3", Req::Held(0, 16, ids.clone()), 7, &own, Some(0));
        assert!(size(&held) < 12_400, "a held Stop with the most ids: {} bytes", size(&held));
        let done = request_call("%3", Req::Killed(ids), None, None);
        assert!(size(&done) < 12_400, "the poller's done over them: {} bytes", size(&done));
    }

    /// POSIX cksum's own check values: the empty text, and 123456789 as `printf` hands it over.
    #[test]
    fn cksum_gives_posix_values() {
        assert_eq!(cksum(b""), 4_294_967_295);
        assert_eq!(cksum(b"123456789"), 930_766_865);
    }

    /// The stamp of the formats at this commit, as cksum gives it for agent-state's joined text. A
    /// format that changes changes it, and the pin row checks agent-state's again.
    #[test]
    fn the_stamp_is_the_cksum_of_names_and_formats() {
        assert_eq!(stamp(), 684971258);
    }

    /// Each sum is tested again after its write, so a #707 cut costs a write and never keeps a
    /// stale count. A window's sum that expands empty is unset.
    #[test]
    fn a_sum_tests_again_after_its_write() {
        let c = put("%1", "-g", "@cockpit_fleet_nb", "nb", false);
        let test = "'#{?#{==:#{E:@cockpit_fmt_nb},#{@cockpit_fleet_nb}},1,0}'";
        let set = "set -gqF -t %1 @cockpit_fleet_nb '#{E:@cockpit_fmt_nb}'";
        assert_eq!(
            c,
            format!(" ; if -F -t %1 {test} {{}} {{ {set} ; if -F -t %1 {test} {{}} {{ {set} }} }}")
        );
        let cells = put("%1", "-", "@cockpit_ctx_all", "cells", true);
        assert!(
            cells.contains("#{e|==:") && cells.contains("{ set -qF -t %1 @cockpit_ctx_all "),
            "{cells}"
        );
        // #810: every set and unset carries -q, so a cut name ends only itself, and its exit 1
        // never drops the retest or the state's mark after it
        let win = put("%1", "-w", "@cockpit_win_state", "state", false);
        assert!(
            win.contains("{ set -wqF -t %1 @cockpit_win_state ") && win.contains("{ set -wqu -t %1 @cockpit_win_state }"),
            "{win}"
        );
        assert!(fleet_sums("%1").contains("set -gqF -t %1 @cockpit_fleet '"), "{}", fleet_sums("%1"));
    }

    /// The poller's call for each state: the state set, or unset for Off over a set one, the review
    /// mark and the subagent counts kept, the stamp on NeedsInput alone and unset for every other
    /// state, which drops the ask too, each set of the list with -q, and the tail last.
    #[test]
    fn the_pollers_call_for_each_state() {
        for st in [State::Running, State::NeedsInput, State::Error, State::Done, State::Off] {
            let c = poll_call("%3", st, Some(1000));
            assert_eq!(c[..6], ["if-shell", "-F", "-t", "%3", c[4].as_str(), ""], "{st:?}");
            let inner = &c[6];
            assert!(inner.ends_with(&format!("{}\"", tail("%3"))), "{st:?}");
            assert!(!inner.contains("@cockpit_review "), "{st:?} keeps the review mark");
            assert_eq!(inner.contains("@panestate_since 1000"), st == State::NeedsInput, "{st:?}");
            assert_eq!(inner.contains("-pqu -t %3 @panestate_ask"), st != State::NeedsInput, "{st:?}");
            assert_eq!(inner.contains("-pqu -t %3 @panestate_since"), st != State::NeedsInput, "{st:?}");
            // the body, before the tail: the tail reads @cockpit_subs for the fleet's sum (NS), so
            // only a set in the body would be a write of a count
            let body = &inner[..inner.len() - tail("%3").len() - 1];
            let body = body.split_once('"').map_or("", |(_, b)| b);
            for set in body.split([';', '{', '}']).map(str::trim).filter(|p| p.starts_with("set-option")) {
                assert!(
                    !set.contains("@cockpit_subs") && !set.contains("@cockpit_bg"),
                    "{st:?} writes no count: {set}"
                );
            }
            for set in body.split(" ; ").filter(|p| p.starts_with("set-option")) {
                assert!(
                    set.starts_with("set-option -pq"),
                    "{st:?}: a cut name ends {set} alone with -q (#1450)"
                );
            }
        }
        let run = poll_call("%3", State::Running, None);
        assert_eq!(run[4], "#{?#{==:#{!=:#{@panestate},running},1},0,1}");
        assert!(
            run[6].starts_with("if -F -t %3 '#{?#{==:#{!=:#{@panestate},running},1},0,1}' '' \"set-option -pq -t %3 @panestate running ; ")
        );
        let off = poll_call("%3", State::Off, None);
        assert_eq!(off[4], "#{?#{==:#{?#{@panestate},1,0},1},0,1}");
        assert!(off[6].contains("\"if -F -t %3 '#{?#{@panestate},0,1}' {} { set-option -pu -t %3 @panestate }"));
        assert!(!poll_call("%3", State::NeedsInput, None)[6].contains("@panestate_since"));
    }

    /// #1908: the ask loses its control bytes, is cut at 120 characters, keeps a trailing `;` with
    /// a backslash, and writes nothing when the pane holds the same text or the ask is empty.
    #[test]
    fn the_ask_is_scrubbed_cut_and_written_only_when_it_differs() {
        let name = format!("{};", "x".repeat(119));
        let c = ask_call("%3", "", &format!("{name} needs you")).expect("a new ask writes");
        assert_eq!(
            c,
            [
                "set-option",
                "-p",
                "-t",
                "%3",
                "@panestate_msg",
                format!("{}\\;", "x".repeat(119)).as_str()
            ]
        );
        assert_eq!(ask_call("%3", &name, &format!("{name} needs you")), None);
        assert_eq!(ask_call("%3", "", "\u{7}\u{1b}"), None);
        let c = ask_call("%3", "", "a\tb\u{1}c").expect("a scrubbed ask writes");
        assert_eq!(c[5], "abc");
    }

    /// #157, #1561, #2112: a Notification's idle is off's unset, refused on done, needs-input and
    /// error and while a task holds the pane, and it drops the stamp and the ask with its key, as
    /// agent-state's notify wrote it. Its notice is needs-input's call, and the text it sets, unsets
    /// or keeps goes ahead of the own part, a trailing `;` kept with a backslash (#1908). The text
    /// loses its control bytes and is cut at 120 characters, the poller's rule.
    #[test]
    fn a_notifications_idle_is_a_sticky_off_and_its_notice_needs_inputs_call_after_its_text() {
        let when = "#{?#{||:#{m/r:^(done|needs-input|error)$,#{@panestate}},#{@cockpit_bg}},0,1}";
        let body = format!("{}{}{}", off_unset("%3"), since_clear("%3"), ask_unset("%3"));
        assert_eq!(
            request_call("%3", Req::Idle, None, None),
            guard("%3", when, &format!("{body}{}", tail("%3")))
        );
        assert_eq!(
            request_call("%3", Req::Notice(Msg::Kept), Some(7), None),
            request_call("%3", Req::NeedsInput, Some(7), None)
        );
        let own = Own::default();
        let part = own_part("%3", &own.config, own.scrub, 7);
        let set: &[&str] = &["set-option", "-pq", "-t", "%3", "@panestate_msg", "make\\;", ";"];
        let unset: &[&str] = &["set-option", "-pqu", "-t", "%3", "@panestate_msg", ";"];
        let none: &[&str] = &[];
        for (m, head) in [(Msg::Set("make;".into()), set), (Msg::Unset, unset), (Msg::Kept, none)] {
            let c = own_call("%3", Req::Notice(m.clone()), 7, &own, None);
            assert_eq!(c[..head.len()], head[..], "{m:?}");
            assert_eq!(c[head.len()..head.len() + part.len()], part[..], "{m:?}");
        }
        let long = format!("a\tb\u{1}{}", "x".repeat(130));
        assert_eq!(ask_text(&long), format!("ab{}", "x".repeat(118)));
    }

    /// #174, #2112: the agent view's relay. agent_needs_input's call is its text, the view part, then
    /// needs-input's call with its stamp and no `@cockpit_fg` refresh. agent_completed's is the view
    /// part alone, with no trailing `;`. With polling off no view part is written, so
    /// agent_needs_input is its text and needs-input's call. The view part sets the mark when unset
    /// and unsets `@cockpit_fg` when set, then the own part's dir and scrub clauses.
    #[test]
    fn a_relays_call_is_its_text_the_view_part_and_needs_inputs_call() {
        let own = Own::from_env(Some(std::ffi::OsStr::new("/c")), None);
        let text: Vec<String> = ["set-option", "-pq", "-t", "%3", "@panestate_msg", "m", ";"]
            .map(String::from)
            .into();
        let view = view_part("%3", &own);
        let needs = needs_call("%3", Some(7), "", None);
        let relay = |msg, view| own_call("%3", Req::Relayed { msg, view }, 7, &own, None);
        assert_eq!(
            relay(Some(Msg::Set("m".into())), true),
            [text.clone(), view.clone(), needs.clone()].concat()
        );
        assert_eq!(relay(Some(Msg::Set("m".into())), false), [text, needs.clone()].concat());
        assert_eq!(relay(None, true), view[..view.len() - 1]);
        assert_eq!(relay(None, false), Vec::<String>::new());
        assert_eq!(needs, request_call("%3", Req::NeedsInput, Some(7), None));
        let j = view.join(" ");
        assert!(
            j.starts_with(
                "if-shell -F -t %3 #{!=:#{@cockpit_agentview},1} set-option -pq -t %3 @cockpit_agentview 1 ; \
                 if-shell -F -t %3 #{@cockpit_fg} set-option -pqu -t %3 @cockpit_fg ; \
                 set-option -pq -t %3 @cockpit_cfg /c ;"
            ),
            "{j}"
        );
        assert!(!j.contains("@cockpit_job"), "{j}");
    }

    /// A recount is the guarded call with a test that always reads 1 and the tail alone as its body,
    /// as agent-state sent it: no write of the pane's own state, ask, stamp or marks.
    #[test]
    fn a_recount_is_the_tail_under_a_test_that_reads_1() {
        let c = recount_call("%3");
        let mark = "display-message -p -t %3 'cockpit-mark:0:#{@panestate}:#{pane_id}:#{pid}'";
        assert_eq!(c, guard("%3", "1", &format!("{mark}{}", tail("%3"))));
        assert_eq!(c[4], "#{?#{==:1,1},0,1}");
        assert!(c[6].starts_with(&format!(
            "if -F -t %3 '#{{?#{{==:1,1}},0,1}}' '' \"{mark} ; if -F '#{{?#{{==:#{{@cockpit_fmt_v}},"
        )));
        assert!(!c[6].contains("@panestate "), "a recount writes no state");
        assert!(!c[6].contains("@cockpit_fg"), "a recount writes no fg mark");
    }

    /// A running request is refused when the pane reads running, and else sets it, drops the
    /// review mark, clears the stamp and the ask, and ends with the tail: no fg mark, no count. The
    /// held ids' unset follows the guard (#1565).
    #[test]
    fn a_running_request_sets_running_and_drops_the_review_mark() {
        let c = request_call("%3", Req::Running, None, None);
        let body = "set-option -pq -t %3 @panestate running ; set-option -pqu -t %3 @cockpit_review";
        let body = format!("{body}{}{}", since_clear("%3"), ask_unset("%3"));
        let g = guard("%3", "#{!=:#{@panestate},running}", &format!("{body}{}", tail("%3")));
        assert_eq!(c[..g.len()], g[..]);
        assert_eq!(c[g.len()..], ids_clear("%3")[..], "then the held ids' unset (#1565)");
        assert_eq!(c[4], "#{?#{==:#{!=:#{@panestate},running},1},0,1}");
        assert!(!c[6].contains("-t %3 @cockpit_fg"), "a request writes no fg mark");
        assert!(!c[6].contains("-t %3 @cockpit_subs"), "the running request sets no count");
    }

    /// #2112: a prompt's request is running's call after `@cockpit_bg`'s unset, as agent-state's
    /// UserPromptSubmit sent it, and a SubagentStart's is running's call with the guard refused over
    /// needs-input that holds an ask's key, the 0 test of [`keyed`].
    #[test]
    fn a_prompt_clears_the_held_count_first_and_a_subagent_start_keeps_a_keyed_ask() {
        let run = request_call("%3", Req::Running, None, None);
        let prompt = request_call("%3", Req::Prompt, None, None);
        let n = bg_clear("%3").len();
        assert_eq!(prompt[..n], bg_clear("%3")[..], "the unsets come first");
        let m = run.len() - ids_clear("%3").len();
        assert_eq!(prompt[n..], run[..m], "running's guarded call after the unsets");
        // #1565: the held ids go with the count
        assert_eq!(
            bg_clear("%3")[8..],
            [
                "if-shell",
                "-F",
                "-t",
                "%3",
                "#{?#{==:#{@cockpit_bg_ids},},1,0}",
                "",
                "set-option -pqu -t %3 @cockpit_bg_ids ; if -F -t %3 '#{?#{==:#{@cockpit_bg_ids},},1,0}' {} { set-option -pqu -t %3 @cockpit_bg_ids }",
                ";"
            ]
        );
        assert_eq!(
            bg_clear("%3")[..8],
            [
                "if-shell",
                "-F",
                "-t",
                "%3",
                "#{?#{==:#{@cockpit_bg},},1,0}",
                "",
                "set-option -pqu -t %3 @cockpit_bg ; if -F -t %3 '#{?#{==:#{@cockpit_bg},},1,0}' {} { set-option -pqu -t %3 @cockpit_bg }",
                ";"
            ]
        );
        let sub = request_call("%3", Req::SubagentStart, None, None);
        let when = "#{?#{&&:#{==:#{@panestate},needs-input},#{@panestate_ask}},0,#{!=:#{@panestate},running}}";
        assert_eq!(sub[4], format!("#{{?#{{==:{when},1}},0,1}}"));
        assert_eq!(sub[6].replace(when, "W"), run[6].replace("#{!=:#{@panestate},running}", "W"));
        for w in ["prompt", "subagent-start", "SubagentStart"] {
            assert_eq!(Req::of(w), None, "{w:?}");
        }
    }

    /// #1403, #1487, #1489: a tool call's running ends a waiting ask with a key only on that key,
    /// by the rule agent-state held at c7096466 (scripts/agent-state:459, :462, :464): PreToolUse
    /// by the asking agent, PostToolUse by that agent and tool, the main thread's agent empty, and
    /// never for a refused caller. Over no keyed ask each is running's own guard, with running's
    /// body.
    #[test]
    fn a_tool_calls_running_ends_a_keyed_ask_only_on_its_key() {
        let run = request_call("%3", Req::Running, None, None);
        let wrap =
            |t: &str| format!("#{{?#{{&&:#{{==:#{{@panestate}},needs-input}},#{{@panestate_ask}}}},{t},#{{!=:#{{@panestate}},running}}}}");
        let agent = || Caller::Agent("a1".into());
        for (r, test) in [
            (Req::PreTool(Caller::Main), "#{m:/*,#{@panestate_ask}}"),
            (Req::PreTool(agent()), "#{m:a1/*,#{@panestate_ask}}"),
            (Req::PreTool(Caller::Refused), "0"),
            (Req::PostTool(Caller::Main, "Bash".into()), "#{==:#{@panestate_ask},/Bash}"),
            (Req::PostTool(agent(), "Bash".into()), "#{==:#{@panestate_ask},a1/Bash}"),
            (Req::PostTool(agent(), String::new()), "#{==:#{@panestate_ask},a1/}"),
            (Req::PostTool(Caller::Refused, "Bash".into()), "0"),
        ] {
            let when = wrap(test);
            let c = request_call("%3", r.clone(), None, None);
            assert_eq!(c[4], format!("#{{?#{{==:{when},1}},0,1}}"), "{r:?}");
            assert_eq!(
                c[6].replace(&when, "W"),
                run[6].replace("#{!=:#{@panestate},running}", "W"),
                "{r:?}"
            );
        }
    }

    /// #2112: every pane-state state but TeammateIdle's wake and a held Stop carries the pane's own
    /// part, as each one's agent-state line wrote it before #2112, a SessionStart's off too. No
    /// request does: a request's call is request_call's, off's as well, with no own part in it.
    #[test]
    fn the_own_part_rides_every_hook_state_but_the_wake() {
        for r in [
            Req::Prompt,
            Req::SubagentStart,
            Req::PreTool(Caller::Main),
            Req::PostTool(Caller::Main, "Edit".into()),
            Req::Asked(None),
            Req::Failed(false),
            Req::Stopped,
            Req::Off(None),
            Req::Ended(End::Keep, None),
            Req::Notice(Msg::Kept),
            Req::Idle,
        ] {
            assert!(owns(&r), "{r:?}");
        }
        let relayed = Req::Relayed { msg: None, view: true };
        for r in [
            Req::Wake,
            Req::TurnStart,
            Req::Running,
            Req::NeedsInput,
            Req::Error,
            Req::Done,
            Req::Held(1, 2, String::new()),
            relayed,
            Req::Recount,
        ] {
            assert!(!owns(&r), "{r:?}");
        }
        let off = request_call("%3", Req::Off(None), Some(7), None).join(" ");
        assert!(!off.contains("@cockpit_agentview") && !off.contains("@cockpit_fg"), "{off}");
    }

    /// #2112, #323, #448, #1817: a SessionEnd's call is its own part with `@cockpit_fg` unset when
    /// set, then its folder clauses, then off's call with no refresh. The live session's own part
    /// unsets the job marks with -q and sets `@cockpit_fg` last, with -q, only when they read empty
    /// (#810). clear and resume keep the folder, the record and the bill. A record drops the folder
    /// and its name, no record drops them only when the folder is the hooks' own, and either then
    /// drops the hooks' folder, the record and the bill.
    #[test]
    fn a_session_ends_call_is_its_own_part_its_folder_and_offs_call() {
        let own = Own::default();
        let call = |e: End| own_call("%3", Req::Ended(e, None), 7, &own, None).join(" ");
        let refresh = concat!(
            "#{?#{@cockpit_fg},0,1} set-option -pqu -t %3 @cockpit_job ; ",
            "set-option -pqu -t %3 @cockpit_job_name ; set-option -pqu -t %3 @cockpit_job_state ; ",
            "set-option -pqu -t %3 @cockpit_job_session ; if -F -t %3 ",
            "'#{?#{==:#{@cockpit_job}#{@cockpit_job_name}#{@cockpit_job_state}#{@cockpit_job_session},},1,0}' ",
            "{ set-option -pq -t %3 @cockpit_fg 7 } ;"
        );
        let part = own_part("%3", &own.config, own.scrub, 7).join(" ");
        assert!(part.contains(refresh), "{part}");
        let part = part.replace(refresh, "#{@cockpit_fg} set-option -pqu -t %3 @cockpit_fg ;");
        let off = request_call("%3", Req::Off(None), Some(7), None).join(" ");
        let tail = [
            "@cockpit_cwd",
            "@cockpit_dir_before",
            "@cockpit_claude_pid",
            "@cockpit_bill",
            "@cockpit_bill_file",
            "@cockpit_bill_mod",
            "@cockpit_bill_said",
            "@cockpit_draft",
        ]
        .map(|o| format!(" set-option -pqu -t %3 {o} ;"))
        .concat();
        let dropped = "set-option -pqu -t %3 @cockpit_dir ; set-option -pqu -t %3 @cockpit_dir ; set-option -pqu -t %3 @cockpit_folder ; set-option -pqu -t %3 @cockpit_folder ;";
        assert_eq!(call(End::Keep), format!("{part} {off}"));
        assert_eq!(call(End::Back("/w".into())), format!("{part} {dropped}{tail} {off}"));
        assert_eq!(call(End::Bare), format!("{part} {dropped}{tail} {off}"));
        let hooks = "if-shell -F -t %3 #{?#{==:#{@cockpit_dir},#{@cockpit_cwd}},1,0} set-option -pqu -t %3 @cockpit_dir ; set-option -pqu -t %3 @cockpit_dir ; set-option -pqu -t %3 @cockpit_folder ; set-option -pqu -t %3 @cockpit_folder ;";
        assert_eq!(call(End::Unrecorded), format!("{part} {hooks}{tail} {off}"));
        assert!(!off.contains("@cockpit_fg"), "{off}");
    }

    /// #2112, #1604: a failed turn's call is error's guarded call, then auto mode's account-auto
    /// for the pane, with limit for a turn that failed on its rate limit, after the guard and only
    /// while @cockpit_switch is set.
    #[test]
    fn a_failed_turn_is_errors_call_then_auto_mode() {
        let error = request_call("%3", Req::Error, Some(9), None);
        for (limit, run) in [
            (false, r#"run-shell -b "exec #{@cockpit_state_cmd} account-auto %3""#),
            (true, r#"run-shell -b "exec #{@cockpit_state_cmd} account-auto %3 limit""#),
        ] {
            let mut want = error.clone();
            let on = "#{&&:#{@cockpit_switch},#{@cockpit_state_cmd}}";
            want.extend([";", "if-shell", "-F", "-t", "%3", on, run].map(String::from));
            assert_eq!(request_call("%3", Req::Failed(limit), Some(9), None), want, "{limit}");
        }
    }

    /// #2112, #310, #1604: a Stop's done is done's call, the counts unset first, then auto mode's
    /// account-auto with no limit. A held Stop's call is the two counts alone, each set only when it
    /// differs, the subagents' with the formats' write and the fleet's sums, with no guard and no
    /// state, and a count of 0 unset.
    #[test]
    fn a_stops_done_is_dones_call_then_auto_mode_and_a_held_one_its_counts() {
        let on = "#{&&:#{@cockpit_switch},#{@cockpit_state_cmd}}";
        let run = r#"run-shell -b "exec #{@cockpit_state_cmd} account-auto %3""#;
        let mut want = request_call("%3", Req::Done, Some(9), None);
        want.extend([";", "if-shell", "-F", "-t", "%3", on, run].map(String::from));
        assert_eq!(request_call("%3", Req::Stopped, Some(9), None), want);
        let more = format!(" ; {}{}", defs(), fleet_sums("%3"));
        let subs_set = "set-option -pq -t %3 @cockpit_subs 2";
        let subs = format!("{subs_set} ; if -F -t %3 '#{{?#{{==:#{{@cockpit_subs}},2}},1,0}}' {{}} {{ {subs_set} }}{more}");
        let want: Vec<String> = [
            "if-shell",
            "-F",
            "-t",
            "%3",
            "#{?#{==:#{@cockpit_subs},2},1,0}",
            "",
            subs.as_str(),
            ";",
        ]
        .into_iter()
        .chain([
            "if-shell",
            "-F",
            "-t",
            "%3",
            "#{?#{==:#{@cockpit_bg},3},1,0}",
            "",
            "set-option -pq -t %3 @cockpit_bg 3 ; if -F -t %3 '#{?#{==:#{@cockpit_bg},3},1,0}' {} { set-option -pq -t %3 @cockpit_bg 3 }",
            ";",
            "if-shell",
            "-F",
            "-t",
            "%3",
            "#{?#{==:#{@cockpit_bg_ids},},1,0}",
            "",
            "set-option -pqu -t %3 @cockpit_bg_ids ; if -F -t %3 '#{?#{==:#{@cockpit_bg_ids},},1,0}' {} { set-option -pqu -t %3 @cockpit_bg_ids }",
        ])
        .map(String::from)
        .collect();
        assert_eq!(request_call("%3", Req::Held(2, 3, String::new()), Some(9), None), want);
        // #1565: a Stop held by shells and monitors alone writes their ids, tested as a count is
        let ids = request_call("%3", Req::Held(0, 2, "b1.m1".into()), Some(9), None);
        assert_eq!(
            ids[ids.len() - 3..],
            [
                "#{?#{==:#{@cockpit_bg_ids},b1.m1},1,0}",
                "",
                "set-option -pq -t %3 @cockpit_bg_ids b1.m1 ; if -F -t %3 '#{?#{==:#{@cockpit_bg_ids},b1.m1},1,0}' {} { set-option -pq -t %3 @cockpit_bg_ids b1.m1 }",
            ]
        );
        let none = request_call("%3", Req::Held(0, 1, String::new()), Some(9), None);
        assert_eq!(
            none[4..7],
            [
                "#{?#{==:#{@cockpit_subs},},1,0}".to_string(),
                String::new(),
                format!(
                    "set-option -pqu -t %3 @cockpit_subs ; if -F -t %3 '#{{?#{{==:#{{@cockpit_subs}},}},1,0}}' {{}} {{ set-option -pqu -t %3 @cockpit_subs }}{more}"
                )
            ]
        );
        assert!(!none.iter().any(|w| w.contains("@panestate ")), "a held Stop writes no state");
        // #2112: a Stop that changes the ◆ recounts the pane's sums, with no state of its own
        assert_eq!(request_call("%3", Req::Recount, Some(9), None), recount_call("%3"));
    }

    /// #1565: a running that shows a turn under way with no prompt, a review a held Stop handed
    /// over, a teammate's wake, a main turn's start (turn-start, #2799) or a tool call, unsets the
    /// held ids after its guarded call, in the
    /// hook's own call too, so the poller never takes a task's kill for that turn's end. The count
    /// stays: a subagent's tool calls run while it holds the pane.
    #[test]
    fn a_turn_under_way_drops_the_held_ids_and_keeps_the_count() {
        let clear = ids_clear("%3");
        assert_eq!(
            clear,
            [
                ";",
                "if-shell",
                "-F",
                "-t",
                "%3",
                "#{?#{==:#{@cockpit_bg_ids},},1,0}",
                "",
                "set-option -pqu -t %3 @cockpit_bg_ids ; if -F -t %3 '#{?#{==:#{@cockpit_bg_ids},},1,0}' {} { set-option -pqu -t %3 @cockpit_bg_ids }",
            ]
        );
        for r in [
            Req::Running,
            Req::Wake,
            Req::TurnStart,
            Req::PreTool(Caller::Main),
            Req::PostTool(Caller::Main, "Bash".into()),
        ] {
            let c = request_call("%3", r.clone(), None, Some(0));
            assert_eq!(c[c.len() - clear.len()..], clear[..], "{r:?}");
            assert!(own_call("%3", r.clone(), 7, &Own::default(), Some(0)).ends_with(&clear), "{r:?}");
            assert!(!c.join(" ").contains("-t %3 @cockpit_bg "), "{r:?} keeps the count");
        }
    }

    /// #1565: a pane held by shells and monitors leaves running only when the transcript names
    /// each of its ids killed: one still running, a foreign id, an id that is not plain or no ids
    /// give no call. The call is Stopped's writes in one body under a whole test that the held ids
    /// are still these and done's guard passes, so a prompt or a Stop that came since, which unset
    /// or rewrote the ids or wrote done, keeps the pane as it is.
    #[test]
    fn a_held_pane_leaves_running_only_when_each_held_task_was_killed() {
        let notes = |n: &[(&str, &str)]| n.iter().map(|(i, s)| (i.to_string(), s.to_string())).collect::<Vec<_>>();
        let killed = |ids: &[&str]| notes(&ids.iter().map(|i| (*i, "killed")).collect::<Vec<_>>());
        let call = |ids: &str, n: &[(String, String)]| held_ended("%3", ids, n).0;
        assert_eq!(call("b1.m1", &killed(&["b1"])), None, "one still runs");
        assert_eq!(call("b1.m1", &killed(&["x9", "b1"])), None, "a foreign id ends nothing");
        assert_eq!(call("b1.m1", &killed(&[])), None);
        let odd = "b1}#(touch x)";
        assert_eq!(call(odd, &killed(&[odd])), None, "an id that is not plain");
        assert_eq!(call("", &killed(&[""])), None, "no ids");
        assert_eq!(
            call("b1.m1", &notes(&[("b1", "killed"), ("m1", "completed")])),
            None,
            "only killed ends"
        );
        // another status on a held id with no killed line is logged, a foreign id's is not
        let (c, said) = held_ended(
            "%3",
            "b1.m1",
            &notes(&[("b1", "killed"), ("m1", "lost"), ("x9", "lost"), ("m1", "a b")]),
        );
        assert_eq!(c, None);
        assert_eq!(
            said,
            [
                "%3: held task m1 has status lost, which ends no hold",
                "%3: held task m1 has status that is not plain, which ends no hold"
            ]
        );
        assert_eq!(
            held_ended("%3", "b1.m1", &notes(&[("b1", "completed"), ("b1", "killed")])).1,
            Vec::<String>::new()
        );
        let (c, said) = held_ended("%3", "b1.m1", &killed(&["m1", "x9", "b1"]));
        assert!(said.is_empty());
        let c = c.expect("both were killed");
        assert_eq!(c, call_with("%3", &Req::Killed("b1.m1".into()), None, "", None));
        let when = format!("#{{&&:#{{==:#{{@cockpit_bg_ids}},b1.m1}},{DONE_WHEN}}}");
        let run = format!("#{{?#{{==:{when},1}},1,0}}");
        assert_eq!(c[..5], ["if-shell", "-F", "-t", "%3", run.as_str()]);
        assert_eq!(c.len(), 6, "nothing outside the guard");
        let body = &c[5];
        for w in [
            "set-option -pq -t %3 @panestate done",
            "set-option -pqu -t %3 @cockpit_bg ",
            "set-option -pqu -t %3 @cockpit_bg_ids",
            "run-shell -b \\\"exec #{@cockpit_state_cmd} account-auto %3\\\"",
        ] {
            assert!(body.contains(w), "{w}: {body}");
        }
        assert!(!body.contains("@panestate_ask"), "done keeps the ask, as Stopped's does");
    }

    /// #2112: the own part reads CLAUDE_CONFIG_DIR as agent-state does, empty as unset, a control
    /// byte of the C locale (0x00-0x1F, 0x7F) as a dir it cannot record and a C1 character or U+2028
    /// as one it records, bytes that are not UTF-8 as Bad (#2401), and the env scrub by
    /// lib/hook.sh's scrub_on: 1, true, yes or on in any case, with its spaces trimmed.
    #[test]
    fn the_own_part_reads_the_config_dir_and_the_scrub_as_agent_state() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let cfg = |v: Option<&OsStr>| Own::from_env(v, None).config;
        assert_eq!(cfg(None), Config::None);
        assert_eq!(cfg(Some(OsStr::new(""))), Config::None);
        assert_eq!(cfg(Some(OsStr::new("/c/x;"))), Config::Dir("/c/x;".into()));
        assert_eq!(cfg(Some(OsStr::new("/c/\tx"))), Config::Bad);
        assert_eq!(cfg(Some(OsStr::new("/c/\u{7f}x"))), Config::Bad);
        for d in ["/c/\u{85}x", "/c/\u{2028}x"] {
            assert_eq!(cfg(Some(OsStr::new(d))), Config::Dir(d.into()), "{d:?}");
        }
        assert_eq!(cfg(Some(OsStr::from_bytes(b"/c/\xffx"))), Config::Bad);
        let on = |v: &str| Own::from_env(None, Some(OsStr::new(v))).scrub;
        for v in ["1", "true", " YES ", "\tOn\n"] {
            assert!(on(v), "{v:?}");
        }
        for v in ["", "0", "off", "y", "1 1"] {
            assert!(!on(v), "{v:?}");
        }
    }

    /// #2112: the hook's own state call is the own part, then the request's call with `@cockpit_fg`
    /// refreshed last in the guarded body before the tail, a prompt's held count still unset ahead of
    /// its guard. With no dir and the scrub off, the dir and its mark are unset and the scrub's
    /// message taken back.
    #[test]
    fn the_own_call_puts_the_own_part_first_and_the_fg_refresh_inside_the_guard() {
        let own = own_part("%3", &Config::None, false, 7);
        let c = own_call("%3", Req::Prompt, 7, &Own::default(), None);
        assert_eq!(c[..own.len()], own[..]);
        let (rest, run) = (&c[own.len()..], request_call("%3", Req::Prompt, Some(7), None));
        let n = bg_clear("%3").len();
        let fg = concat!(
            " ; if -F -t %3 '#{?#{==:#{@cockpit_job}#{@cockpit_job_name}#{@cockpit_job_state}#{@cockpit_job_session},},1,0}' ",
            "{ set-option -pq -t %3 @cockpit_fg 7 }"
        );
        assert_eq!(
            (rest.len(), &rest[..n + 6]),
            (n + 7, &run[..n + 6]),
            "the held count's and ids' unsets, then the guard"
        );
        assert!(rest[n + 6].contains(&format!("@panestate_ask{fg} ; ")), "{rest:?}");
        assert_eq!(rest[n + 6].replace(fg, ""), run[n + 6]);
        let joined = own.join(" ");
        for w in [
            "set-option -pqu -t %3 @cockpit_cfg ;",
            "set-option -pqu -t %3 @cockpit_cfg_unseen ;",
            "#{==:#{@cockpit_poll_err},with CLAUDE_CODE_SUBPROCESS_ENV_SCRUB",
            "if-shell -F -t %3 #{@cockpit_agentview} set-option -pqu -t %3 @cockpit_agentview ;",
            "set-option -pqu -t %3 @cockpit_job_session ; if -F -t %3 '#{?#{==:#{@cockpit_job}",
        ] {
            assert!(joined.contains(w), "{w}: {joined}");
        }
        let hid = own_part("%3", &Config::None, true, 7).join(" ");
        assert!(hid.contains("set-option -pq -t %3 @cockpit_cfg_unseen 1 ;"), "{hid}");
        let bad = own_part("%3", &Config::Bad, false, 7).join(" ");
        assert!(
            bad.contains(&format!("@cockpit_poll_err {CFG_BAD} ;")) && bad.contains("@cockpit_cfg_unseen bad ;"),
            "{bad}"
        );
    }

    /// #2774: tmux expands each set's option name as a format, and a stall can cut it to "". A plain
    /// set then fails, and the client exits 1, so the hook read its whole call as refused and skipped
    /// the states sent on their own. So every set and unset of the own part, of a SessionEnd's own
    /// part and of the relay's view part carries -q: the agent view's mark, the `@cockpit_fg` unset
    /// and the scrub's note and its take-back among them, for each config and scrub.
    #[test]
    fn every_set_of_the_own_and_view_parts_carries_q() {
        let plain = |c: &[String]| -> Vec<String> {
            let j = c.join(" ");
            let w: Vec<&str> = j.split(' ').collect();
            w.windows(2)
                .enumerate()
                .filter(|(_, s)| s[0] == "set-option" && !s[1].contains('q'))
                .map(|(i, _)| w[i..(i + 5).min(w.len())].join(" "))
                .collect()
        };
        for config in [Config::None, Config::Bad, Config::Dir("/c".into())] {
            for scrub in [false, true] {
                let own = Own {
                    config: config.clone(),
                    scrub,
                };
                for (what, c) in [
                    ("own part", own_part("%3", &config, scrub, 7)),
                    (
                        "SessionEnd's own part",
                        own_part_with("%3", &config, scrub, &unview("%3"), &unfg("%3")),
                    ),
                    ("view part", view_part("%3", &own)),
                ] {
                    assert_eq!(plain(&c), Vec::<String>::new(), "{what}, {config:?}, scrub {scrub}");
                }
            }
        }
    }

    /// Each of the eight verbs names its request, and any other word, a hook-only verb included,
    /// names none.
    #[test]
    fn each_verb_names_its_request() {
        for (w, r) in [
            ("running", Req::Running),
            ("needs-input", Req::NeedsInput),
            ("error", Req::Error),
            ("done", Req::Done),
            ("off", Req::Off(None)),
            ("interrupted", Req::Interrupted),
            ("input-ended", Req::InputEnded),
            ("turn-start", Req::TurnStart),
            ("auto", Req::Auto),
            ("retry", Req::Retry),
        ] {
            assert_eq!(Req::of(w), Some(r), "{w:?}");
        }
        for w in ["notify", "recount", "Running", "input_ended", "wake", ""] {
            assert_eq!(Req::of(w), None, "{w:?}");
        }
        assert_eq!(main(&[String::from("running"), String::from("3")]), 2);
        assert_eq!(main(&[String::from("running")]), 2);
    }

    /// #2799: turn-start lifts done, error or no state, and leaves running and a waiting ask. Its
    /// body is running's, which drops the review mark, then the stamp and the ask cleared.
    #[test]
    fn turn_start_lifts_done_error_or_none_and_drops_the_review_mark() {
        let body = format!("{}{}{}", running("%3", None), since_clear("%3"), ask_unset("%3"));
        let when = "#{?#{@panestate},#{m/r:^(done|error)$,#{@panestate}},1}";
        let c = request_call("%3", Req::TurnStart, None, None);
        let g = guard("%3", when, &format!("{}{}", quoted(&body), tail("%3")));
        assert_eq!(c[..g.len()], g[..]);
        assert_eq!(c[g.len()..], ids_clear("%3")[..], "then the held ids' unset (#1565)");
        assert!(body.contains("set-option -pqu -t %3 @cockpit_review"), "{body}");
    }

    /// #2806: auto is the Stop's auto part alone, as its own call with no leading `;`, and runs
    /// account-auto only while the switch is set and the pane reads done or error, in that one
    /// if-shell.
    #[test]
    fn auto_is_the_stops_auto_part_alone_under_done_or_error() {
        let on = "#{&&:#{@cockpit_switch},#{&&:#{@cockpit_state_cmd},#{m/r:^(done|error)$,#{@panestate}}}}";
        let run = r#"run-shell -b "exec #{@cockpit_state_cmd} account-auto %3""#;
        let want: Vec<String> = ["if-shell", "-F", "-t", "%3", on, run].map(String::from).into();
        assert_eq!(request_call("%3", Req::Auto, Some(9), None), want);
        assert_eq!(auto_part("%3", false, None)[6], run);
        assert_eq!(sets(&Req::Auto), None);
        assert!(!owns(&Req::Auto));
    }

    /// #2673: retry is auto's call with the spent mark of the pane's own claude in its gate too:
    /// the switch set, the pane done or error, and the mark naming `@cockpit_claude_pid`.
    #[test]
    fn retry_is_autos_call_behind_the_spent_mark_of_its_own_claude() {
        let mine = "#{&&:#{@cockpit_claude_pid},#{m:* #{@cockpit_claude_pid},#{@cockpit_spent}}}";
        let over = "#{m/r:^(done|error)$,#{@panestate}}";
        let on = format!("#{{&&:#{{@cockpit_switch}},#{{&&:#{{@cockpit_state_cmd}},#{{&&:{over},{mine}}}}}}}");
        let run = r#"run-shell -b "exec #{@cockpit_state_cmd} account-auto %3""#;
        let want: Vec<String> = ["if-shell", "-F", "-t", "%3", on.as_str(), run].map(String::from).into();
        assert_eq!(request_call("%3", Req::Retry, Some(9), None), want);
        assert_eq!(sets(&Req::Retry), None);
        assert!(!owns(&Req::Retry));
    }

    /// interrupted and input-ended have no hook, so no pin row: interrupted runs from any state and
    /// input-ended only over a main-thread ask, each with off's idle body, which keeps the marks and
    /// counts, and each drops the ask and clears the stamp. off ends the session and drops them.
    #[test]
    fn interrupted_and_input_ended_keep_the_marks_and_off_drops_them() {
        let idle = format!("{}{}{}", off_unset("%3"), since_clear("%3"), ask_unset("%3"));
        let t = tail("%3");
        assert_eq!(
            request_call("%3", Req::Interrupted, None, None),
            guard("%3", "1", &format!("{idle}{t}"))
        );
        assert_eq!(
            request_call("%3", Req::InputEnded, None, None),
            guard(
                "%3",
                "#{&&:#{==:#{@panestate},needs-input},#{m:/*,#{@panestate_ask}}}",
                &format!("{idle}{t}")
            )
        );
        let off = request_call("%3", Req::Off(None), None, None);
        assert!(off[6].contains(&ended_unset("%3")), "off drops the marks and counts");
        let ids = " ; set-option -pqu -t %3 @cockpit_bg_ids";
        assert!(ended_unset("%3").ends_with(ids), "and the held ids (#1565)");
        assert_eq!(off.len(), 7, "a request's off deletes no buffer");
        // #2112: the plugin's off deletes the queued review's buffer, last in the call
        let gone = request_call("%3", Req::Off(Some("cockpit-review-3".into())), None, None);
        assert_eq!(
            (gone[..8].to_vec(), &gone[8..]),
            ([off, vec![";".into()]].concat(), &buffer_drop("%3", "1", "cockpit-review-3")[..])
        );
        let ended = own_call(
            "%3",
            Req::Ended(End::Keep, Some("cockpit-review-3".into())),
            7,
            &Own::default(),
            None,
        );
        assert_eq!(
            ended[ended.len() - 7..],
            [&[";".to_string()][..], &buffer_drop("%3", "1", "cockpit-review-3")].concat()[..]
        );
        assert_eq!(
            buffer_drop("%3", "1", "cockpit-review-3"),
            ["if-shell", "-F", "-t", "%3", "1", "delete-buffer -b cockpit-review-3"]
        );
        // tail()'s fleet sum reads #{@cockpit_subs} in every call, so the test is for the unsets
        for r in [Req::Interrupted, Req::InputEnded] {
            let c = request_call("%3", r.clone(), None, None);
            for o in [
                "@cockpit_subs",
                "@cockpit_bg",
                "@cockpit_bg_ids",
                "@cockpit_review",
                "@cockpit_review_queued",
            ] {
                assert!(!c[6].contains(&format!("set-option -pqu -t %3 {o} ")), "{r:?} keeps {o}");
            }
        }
        let done = request_call("%3", Req::Done, None, None);
        assert_eq!(done[..24], subs_clear("%3")[..], "done clears the counts and the held ids first");
        assert_eq!(done.len(), 31);
    }

    /// A request exits 0 when tmux took its call, 4 for a nested claude's, which wrote nothing, and
    /// 1 for a failure.
    #[test]
    fn a_requests_exit_is_0_4_or_1() {
        assert_eq!(exit_of(&Ok(Sent::Written)), 0);
        assert_eq!(exit_of(&Ok(Sent::Nested)), 4);
        assert_eq!(exit_of(&Err("tmux refused the call: no such session: %9".into())), 1);
    }

    /// #1992: a request from its own pane asks the launch gate. A nested claude's writes nothing,
    /// an unread walk fails with why, and a top claude, or none, writes. A request for another pane
    /// asks nothing.
    #[test]
    fn the_gate_is_asked_on_the_panes_own_request_alone() {
        let why = "cannot read the environment of claude 8";
        assert_eq!(gated(false, || unreachable!("another pane's request asks nothing")), Ok(true));
        assert_eq!(gated(true, || Launch::Nested), Ok(false));
        assert_eq!(gated(true, || Launch::Unread(why.into())), Err(why.to_string()));
        assert_eq!(gated(true, || Launch::Top), Ok(true));
        assert_eq!(gated(true, || Launch::NoClaude), Ok(true));
    }

    /// Batches stay under 12000 bytes, counted in bytes, so a multibyte mark counts each of its
    /// bytes, and keep the clauses' order. A clause that would reach the limit starts the next.
    #[test]
    fn a_batch_stays_under_the_limit_in_bytes() {
        let c: Vec<String> = (0..30).map(|i| format!(" ; {i:02}{}", "▲".repeat(332))).collect();
        assert_eq!(c[0].len(), 1001);
        let b = batches(&c);
        assert!(b.iter().all(|b| b.len() < BATCH_MAX));
        assert_eq!(b.iter().map(String::len).collect::<Vec<_>>(), [11011, 11011, 8008]);
        assert_eq!(b.concat(), c.concat());
        assert_eq!(batches(&[]), Vec::<String>::new());
    }

    /// The seq test rides in the window list's format, and only for a seq of digits.
    #[test]
    fn the_window_list_holds_the_seq_test_for_digits_alone() {
        assert_eq!(window_format(Some("007")), "#{?#{==:#{@cockpit_sweep_seq},007},#{window_id},}");
        for s in [None, Some(""), Some("5a"), Some("-1")] {
            assert_eq!(window_format(s), "#{window_id}", "{s:?}");
        }
    }

    /// #2711: on a pane that runs no agent, a mark whose pid names no process, or a process with
    /// another start time (the pid handed on), is gone: the queued review's buffer deleted, then
    /// off's body, the mark unset and the tail, each under a test that reads 1 whole only while
    /// the pane holds a state, the mark is unchanged and the pane runs no agent, so a cut test
    /// clears nothing. A pane that runs an agent, by its glob or a version-shaped command, a live
    /// mark, an unreadable stat, an empty mark and one that is not `pid:start` keep it.
    #[test]
    fn a_dead_or_reused_mark_is_gone_and_a_live_one_is_not() {
        let root = std::env::temp_dir().join(format!("cockpit-gone-{}", std::process::id()));
        std::fs::create_dir_all(root.join("42")).unwrap();
        std::fs::write(root.join("42/stat"), "42 (claude) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 777 0\n").unwrap();
        let mark = " ; set-option -pqu -t %3 @cockpit_claude_pid";
        let off = format!(
            "{}{}{mark}{}{}",
            off_unset("%3"),
            ended_unset("%3"),
            since_clear("%3"),
            ask_unset("%3")
        );
        let when = format!(
            "#{{&&:#{{@panestate}},#{{&&:#{{==:#{{@cockpit_claude_pid}},42:9}},{}}}}}",
            no_agent()
        );
        let drop = format!("#{{?#{{==:#{{&&:{when},#{{==:#{{@cockpit_review_queued}},cockpit-review-3}}}},1}},1,0}}");
        let run = format!("#{{?#{{==:{when},1}},1,0}}");
        let inner = format!("if -F -t %3 '{run}' \"{off}{}\"", tail("%3"));
        let want = ["if-shell", "-F", "-t", "%3", &drop, "delete-buffer -b cockpit-review-3", ";"]
            .into_iter()
            .chain(["if-shell", "-F", "-t", "%3", &run, &inner])
            .map(String::from)
            .collect::<Vec<_>>();
        assert_eq!(gone(&root, "%3", "42:9", "0", "sleep"), Some(want), "another start");
        assert!(gone(&root, "%3", "43:777", "", "bash").is_some(), "no such pid");
        // A stat that cannot be read for another reason than a gone pid (here EISDIR) keeps it.
        std::fs::create_dir_all(root.join("44/stat")).unwrap();
        for m in ["42:777", "", "42", "x:777", "42:", "44:9"] {
            assert_eq!(gone(&root, "%3", m, "0", "sleep"), None, "{m:?}");
        }
        for (glob, cmd) in [("1", "claude"), ("0", "2.1.246")] {
            assert_eq!(gone(&root, "%3", "42:9", glob, cmd), None, "an agent runs: {cmd}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
