//! A pane's agent state and the bar's sums that follow it (#2112, #174, #222, #448): the one
//! guarded tmux call that writes `@panestate` and its ask, stamp and counts, and wakes every
//! board in the same call. The poller ([`crate::poll`]) writes each pane it owns through [`poll()`].
//! `cockpit-tui state recount %N` writes a pane's sums after its review mark changes or
//! someone opens it ([`recount()`]), and `cockpit-tui state sweep [SEQ]` writes every window's, session's and the
//! fleet's ([`sweep()`]), each for scripts/agent-state's verb of the same name ([`main`]).
//! `cockpit-tui state <verb> %N` is a request ([`request()`]), cockpit-event's through
//! `agent-state request`. The hook's pane-state plugin writes TeammateIdle's wake through
//! the same send ([`send_with`], #2112).
//!
//! Every request, each of the eight verbs cockpit-event sends, comes from
//! here, and so does the poller's call and every hook's state, the agent view's relayed ones too
//! (#2112). No script builds a state call, so the formats, put's clause, the sums, the wake and
//! the guard ([`guard`]) live here alone.
//!
//! Every set redraws, so each write is a compare in the server: a state already held writes
//! nothing. tmux 3.7+ cuts a format that runs past 100 ms to "" from that point on (#707), so
//! each test reads 1 only when its compare was whole, and anything else writes.
use crate::behind::{BEHIND, Behind, Kind, MATES, QUIET, TURN};
use crate::board::is_pane_id;
use crate::branch::semi_esc;
use crate::data::agents::{RESTARTING, SANDBOX};
use crate::data::agents::{all_digits, left_behind};
use crate::data::pull::PR;
use crate::data::{Launch, NOT_OWN, PANE_PID, TmuxError, WriteError, acts, tmux_said, tmux_set, tmux_write_said};
use crate::hook::subs::asks_read;
use crate::name::{CLAUDE_NOW, OWNED, agents_off};
use crate::out;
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

/// Whether a pane is an agent, for each walk below: not cockpit's own (#1248), and its
/// command in `@cockpit_agents_glob`. `%NP%` is [`NOT_OWN`].
const AGENT: &str = "#{?%NP%,#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},0}";
/// Whether a pane's needs-input counts: an agent's, or a claude's its hooks named behind any other
/// program (#3036), as the bar's `@cockpit_pstate` shows it.
const ASKS: &str = "#{?%NP%,#{||:#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},#{@cockpit_claude_pid}},0}";

// The formats, each written once per stamp into `@cockpit_fmt_<name>` (#713), with `%A%` for
// [`AGENT`], `%Q%` for [`ASKS`], `%O%` for one whose set is its own, not lent by a claude behind it (`@cockpit_lent`,
// #3009), and `%P%` for that one's state. Worst state in the
// window: needs-input, error, running, behind, done, then idle for an agent with no state.
const STATE: &str = "#{?#{m:*needs-input*,#{P:#{?%Q%,#{@panestate},} }},needs-input,#{?#{m:*error*,#{P:%P%}},error,#{?#{m:*running*,#{P:%P%}},running,#{?#{m:*behind*,#{P:%P%}},behind,#{?#{m:*done*,#{P:%P%}},done,#{?#{m:*A*,#{P:#{?%A%,A,}}},idle,}}}}}}";
const SHOWN: &str = "#{?%O%,#{@panestate},} ";
// The second from which each of the window's panes in `behind` counts, as `@cockpit_since_pane` (statusbar.conf) has it, for its tab's circle,
// while that is the window's state. [`summed`] leaves the oldest one.
const SINCE: &str = "#{?#{==:#{@cockpit_win_state},behind},#{P:#{?#{&&:#{&&:#{==:#{@panestate},behind},%O%},#{E:@cockpit_since_pane}},#{E:@cockpit_since_pane} ,}},}";
// The same of the panes that nobody opened since their circle is empty: a tab's circle blinks once its start here is as
// old as that. `@cockpit_opened_mark` in cockpit.tmux has the pane recounted when it is opened.
const CALLS: &str = "#{?#{==:#{@cockpit_win_state},behind},#{P:#{?#{&&:#{&&:#{==:#{@panestate},behind},%O%},#{&&:#{E:@cockpit_since_pane},#{e|<:#{e|-:#{@cockpit_opened},#{E:@cockpit_since_pane}},#{@cockpit_empty_from}}}},#{E:@cockpit_since_pane} ,}},}";
const REVIEW: &str = "#{?#{m:*pending*,#{P:#{?%A%,#{@cockpit_review},} }},1,}";
/// The agents waiting and failed in every session.
const NB: &str = "#{n:#{S:#{W:#{P:#{?#{==:#{@panestate},needs-input},#{?%Q%,x,},}}}}}";
const NE: &str = "#{n:#{S:#{W:#{P:#{?#{==:#{@panestate},error},#{?%O%,x,},}}}}}";
/// The ids of the sessions that hold a waiting agent and a failed one, a space after each: a bar tells
/// from them whether another session does. No session has a value of its own, as a window can be in
/// several, and a pane as a target reaches only one of them (#3097).
const NB_IN: &str = "#{S:#{?#{W:#{P:#{?#{==:#{@panestate},needs-input},#{?%Q%,x,},}}},#{session_id} ,}}";
const NE_IN: &str = "#{S:#{?#{W:#{P:#{?#{==:#{@panestate},error},#{?%O%,x,},}}},#{session_id} ,}}";
/// The panes with a pending review, and the background subagents running, in every session.
const NR: &str = "#{n:#{S:#{W:#{P:#{?#{==:#{@cockpit_review},pending},#{?%A%,x,},}}}}}";
const NS: &str = "#{n:#{S:#{W:#{P:#{?%O%,#{R:x,#{@cockpit_subs}},}}}}}";
/// The bar's fleet marks, which read the counts the sums write just before it. `%NR%` and `%NS%`
/// are [`NR`] and [`NS`]. Touch mode is a client's, so its test is stored escaped.
const FLEET: &str = "#{?#{e|>:#{@cockpit_fleet_nb},0},#[fg=themered bold]!#{@cockpit_fleet_nb}#[default] ,}#{?#{e|>:#{@cockpit_fleet_ne},0},#[fg=themered]##{E:@cockpit_s_error#}#{@cockpit_fleet_ne}#[default] ,}#{?#{e|>:%NR%,0},#[fg=themeblue]##{E:@cockpit_s_review#}%NR%#[default] ,}#{?#{e|>:%NS%,0},##{?##{E:@cockpit_is_touch#}#,#,#[fg=themeyellow]✦%NS%#[default] #},}";
/// The gauge cells the bar's tab budget takes off.
pub(crate) const CELLS: &str = "#{n:#{W:#{?#{E:@cockpit_ctx_on},x#{E:@cockpit_ctx_pct}x,}}}";

/// The formats by name, in the order the stamp reads them.
fn formats() -> [(&'static str, String); 10] {
    let agent = AGENT.replace("%NP%", NOT_OWN);
    let asks = ASKS.replace("%NP%", NOT_OWN);
    let own = format!("#{{?{agent},#{{!:#{{E:@cockpit_lent}}}},0}}");
    let a = |t: &str| {
        t.replace("%P%", SHOWN)
            .replace("%A%", &agent)
            .replace("%Q%", &asks)
            .replace("%O%", &own)
    };
    let fleet = FLEET.replace("%NR%", &a(NR)).replace("%NS%", &a(NS));
    [
        ("state", a(STATE)),
        ("since", a(SINCE)),
        ("calls", a(CALLS)),
        ("review", a(REVIEW)),
        ("nb", a(NB)),
        ("ne", a(NE)),
        ("nb_in", a(NB_IN)),
        ("ne_in", a(NE_IN)),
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
/// ([`NOT_OWN`]).
fn quoted(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$")
}

/// The end of the guarded call's body for `pane`, as it stands inside the call's double quotes
/// ([`quoted`]): the formats' write, the window's, the session's and the fleet's sums, and the
/// wake of every board, `run-shell -C` of `@cockpit_board_wake` (crate::push). The pin row
/// compares it with agent-state's.
pub fn tail(pane: &str) -> String {
    quoted(&format!(" ; {}", sums(pane)))
}

/// What [`tail`] holds, as tmux commands.
fn sums(pane: &str) -> String {
    let all = [defs(), win_sums(pane), cells(pane), fleet_sums(pane)].concat();
    all + " ; run-shell -C '#{@cockpit_board_wake}'"
}

/// Sends `argv`, a call that writes a window's sums ([`win_sums`]), and then sets each tab's starts to the oldest. Every
/// such call goes through here, also one with no answer in time, as it may still land. With `ahead` it can leave its
/// window in no `behind`, so there is no start to look at.
fn summed(argv: &[String], ahead: bool) -> Result<String, WriteError> {
    let said = tmux_write_said(&argv.iter().map(String::as_str).collect::<Vec<_>>());
    if !ahead {
        oldest();
    }
    said
}

/// Each window's `@cockpit_win_since` and `@cockpit_win_calls` that holds more than one start ([`SINCE`], [`CALLS`]) set
/// to the oldest, as no tmux format finds the lowest of a list. A list that another write changed meanwhile stays, and that write's own call follows.
fn oldest() {
    let each = "#{window_id} @cockpit_win_since #{@cockpit_win_since}\n#{window_id} @cockpit_win_calls #{@cockpit_win_calls}";
    let Ok(rows) = tmux_said(&["list-windows", "-a", "-F", each]) else {
        return;
    };
    let mut c: Vec<String> = Vec::new();
    for (w, opt, list) in rows.lines().filter_map(|l| {
        let (w, rest) = l.split_once(' ')?;
        let (opt, list) = rest.split_once(' ')?;
        Some((w, opt, list))
    }) {
        let Some(first) = list
            .split_whitespace()
            .filter_map(|t| t.parse::<u64>().ok())
            .min()
            .filter(|_| list.split_whitespace().count() > 1)
        else {
            continue;
        };
        if !c.is_empty() {
            c.push(";".into());
        }
        let same = format!("#{{==:#{{{opt}}},{list}}}");
        let set = format!("set-option -wq -t {w} {opt} {first}");
        c.extend(["if-shell", "-F", "-t", w, &same, &set].map(String::from));
    }
    if !c.is_empty() {
        tmux_set(&c.iter().map(String::as_str).collect::<Vec<_>>());
    }
}

/// Whether each of `rs` leaves its pane working, waiting or failed, which its window shows before `behind`.
fn ahead(rs: &[Req]) -> bool {
    rs.iter().all(|r| matches!(sets(r), Some(["running" | "needs-input" | "error"])))
}

/// The window's sums on target `t`: its worst state and its review mark.
fn win_sums(t: &str) -> String {
    put(t, "-w", "@cockpit_win_state", "state", false)
        + &put(t, "-w", "@cockpit_win_since", "since", false)
        + &put(t, "-w", "@cockpit_win_calls", "calls", false)
        + &put(t, "-w", "@cockpit_win_review", "review", false)
}

/// The session's gauge cells on target `t`, compared as numbers, so a session with no gauge is never
/// written. The panel sums them too when its copy of its pane's gauge
/// changes (crate::push, #3084).
pub(crate) fn cells(t: &str) -> String {
    put(t, "-", "@cockpit_ctx_all", "cells", true)
}

/// The fleet's sums, global options, with `t` as the target their formats expand on.
fn fleet_sums(t: &str) -> String {
    put(t, "-g", "@cockpit_fleet_nb", "nb", false)
        + &put(t, "-g", "@cockpit_fleet_ne", "ne", false)
        + &put(t, "-g", "@cockpit_fleet_nb_in", "nb_in", false)
        + &put(t, "-g", "@cockpit_fleet_ne_in", "ne_in", false)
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

/// The clauses that clear `@panestate_since` (#225) and [`QUIET`] when set, for any state but NeedsInput.
pub fn since_clear(pane: &str) -> String {
    ["@panestate_since", QUIET]
        .map(|o| format!(" ; if -F -t {pane} '#{{?#{{{o}}},0,1}}' {{}} {{ set-option -pqu -t {pane} {o} }}"))
        .concat()
}

/// The clause that drops every open ask and the text shown.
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
/// `now` when there is one, keeps the ask, makes the work the person's, as they are asked now (#3482), and ends with `more`, clauses that each start with
/// tmux's ` ; `, before the tail. The poller's call has no mark.
fn needs_call(pane: &str, now: Option<u64>, more: &str, mark: Option<Mark>) -> Vec<String> {
    let mut body = format!("set-option -pq -t {pane} @panestate needs-input{}", mark_clause(pane, mark));
    if let Some(n) = now {
        body += &format!(" ; set-option -pq -t {pane} @panestate_since {n}");
    }
    body += &format!(" ; {}", crate::hook::plugins::unseen::persons(pane));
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
/// the state whole must not cover a newer hook's write. Its else body, at both levels
/// ([`cut_else`]), tells a refusal from a cut: silence for the test read whole as 0, a newer write
/// there, and a mark with no pid for anything else, so [`settle`] sends it again. Over needs-input it also needs the ask's
/// key and text unset, as the first call's body had just unset them ([`ask_unset`]): a key or text
/// there is a newer hook's ask, whose needs-input its own guard refused as already there. A newer
/// write of the same state the mark showed, as done over running and running again, is covered,
/// and the next hook puts that right. So is one that came before a resend that is itself cut: the
/// mark of its else shows the newer state, and [`settle`] sends again over it (#2951). The resend carries no `@cockpit_fg` refresh, as the first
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
    let _ = summed(&poll_call(pane, st, now), false); // best effort: the next tick writes again
}

/// The recount of `pane`: the guarded call with a test that always reads 1 and as its body the
/// mark ([`mark_clause`]) and the tail, so its window's, session's and the fleet's sums are written
/// and every board woken, whatever the pane's state. The mark tells a hook of a pane that is
/// gone (#810). It writes nothing of the pane's own.
pub fn recount_call(pane: &str) -> Vec<String> {
    let mark = mark_clause(pane, Some(Mark { at: 0, held: None }));
    guard(pane, "1", &format!("{}{}", &mark[" ; ".len()..], tail(pane)))
}

/// [`recount_call`] sent, with why it failed: tmux refused it or did not answer. A pane that is gone meanwhile is no
/// failure: what closed it has every window's sums written ([`sweep`]).
pub fn recount(pane: &str) -> Result<(), String> {
    summed(&recount_call(pane), false).map_err(|e| e.refused_as(|said| format!("tmux refused the call: {said}")))?;
    Ok(())
}

/// A request with a pane argument (#2112): `cockpit-tui state <verb> %N`, which cockpit-event
/// sends through `agent-state request` for each agent-event line. The review-gate plugin plans
/// running in the hook when a Stop hands a queued review over, and so starts a turn (#2112). The
/// set is closed, so no other word
/// reaches tmux. A request carries no payload, so it writes no ask or key, and sets no count of its
/// own: done clears the counts ahead of its guard ([`counts`]), and off drops them with the
/// marks ([`ended_unset`]). Nor does it write the pane's own part (the agent view's mark,
/// `@cockpit_fg`, the config dir and the scrub's note), which the pane's hooks write. The draft
/// mark's two requests, auto and retry, write no state and are no Req ([`auto_when`]).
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
    /// the queued review's buffer deleted, as off's. Last, the mark of the claude that ends, none when
    /// its process cannot be read (#3064).
    Ended(End, Option<String>, Option<String>),
    /// A pane whose claude is gone with no SessionEnd ([`gone`], #2711): off's body and the mark
    /// unset, under a test that reads 1 whole ([`guard_whole`]) only while
    /// `@cockpit_claude_pid` is still this mark, with
    /// the queued review's buffer deleted first under the same test.
    Gone(String),
    /// #2976: [`Req::Gone`] when another agent in the pane sends a state of its own ([`request()`]):
    /// without the sums, which that state's own call writes.
    Left(String),
    /// Esc, with the tasks that ended.
    Interrupted(Vec<String>),
    /// A main turn that ended with an answer, with the tasks that ended.
    InputEnded(Vec<String>),
    /// A prompt typed in the pane's terminal, by the mod's word, with the agents whose asks are over
    /// ([`crate::hook::subs::over`]). It may start no turn, so the pane goes to [`AFTER`]'s state.
    Typed(Vec<String>),
    /// TeammateIdle's wake, with the teammate's id, which leaves [`BEHIND`]: done, behind, or no state, to
    /// running, with the review mark and an error kept.
    Wake(Option<String>),
    /// A SessionStart that goes on with the pane's work, as a fork's or a compaction's: the pane's
    /// own part alone. The same call writes the session's id, and the config folder must be that
    /// claude's too, as `--fork-session` starts one in a new pane.
    Own,
    /// A main turn's start, cockpit-event's `turn.start` (#2799): running from done, error or no
    /// state, never over a waiting ask, and the review mark dropped, as entering running does. Error
    /// too: Claude Code starts a turn on its own after a failed one, an auto continuation once a
    /// usage limit resets, with no prompt hook, and a prompt queued during a turn runs after its
    /// Stop with no prompt hook of its own, as its UserPromptSubmit ran at Enter.
    TurnStart,
    /// UserPromptSubmit: running, and a new start of the turn ([`begun`]). True for the prompt Claude Code
    /// sends as a task ends or speaks, which goes on with the turn that left the task running. With
    /// the agents whose asks are over ([`crate::hook::subs::over`]).
    Prompt(bool, Vec<String>),
    /// SubagentStart, with the agent's id and type: the agent goes into [`BEHIND`], and the pane to
    /// [`AFTER`]'s state, but never over an open ask (#1403).
    SubagentStart(String, String),
    /// SubagentStop, with the agent's id: it leaves [`BEHIND`] ([`dropped`]).
    AgentEnded(String),
    /// PreToolUse: running. It ends no ask, as calls of one batch run while another of them waits for its answer.
    PreTool(Caller),
    /// PostToolUse: running. It ends the caller's ask with this `<text>/<mark>` ([`Ask`]), no text for a tool the plain rule
    /// refuses, and has what the call did to the tasks.
    PostTool(Caller, String, Task),
    /// PostToolBatch: each call of the caller's batch is over, so all its asks are, also a refused one, which fires no
    /// hook of its own.
    Batch(Caller),
    /// PermissionRequest: needs-input, after its ask is written ([`ask_writes`], #1330, #1403), if
    /// the payload names a tool.
    Asked(Option<Ask>),
    /// StopFailure of the main thread: error, as [`Req::Error`], after which the dispatcher starts
    /// auto mode's account-auto for the pane ([`auto_start`], #1604), with `limit` when this is
    /// true: the turn failed on its rate limit.
    Failed(bool),
    /// Stop with no task in flight that holds the pane (#310, #1561): done, as [`Req::Done`], after
    /// which the dispatcher starts auto mode's account-auto with no limit ([`auto_start`], #1604). With the agents
    /// whose asks are over ([`crate::hook::subs::over`]).
    Stopped(Vec<String>),
    /// Stop while something it started still runs (#310, #313, #1561): behind, after the count of its
    /// subagents and [`BEHIND`]'s value ([`crate::hook::subs::held`]) are written. With the agents
    /// whose asks are over, as [`Req::Stopped`].
    Behind(u32, String, Vec<String>),
    /// The ids of the tasks that left [`BEHIND`] as they were killed (#1565), the poller's ([`held_ended`]):
    /// done once none is left, with a line printed last, on which the poller starts auto mode's
    /// account-auto ([`end_held`]). A turn that runs by then keeps its state.
    Killed(Vec<String>),
    /// A Notification that asks (#157, #1330): needs-input, as [`Req::NeedsInput`], after what
    /// [`Msg`] does with the ask's text. The open asks stay as they are.
    Notice(Msg),
    /// A Notification at idle (#157, #1561): off's unset, refused while the pane is done, waits on
    /// a prompt, failed, or something still runs behind it, and with the ask's text
    /// dropped. A turn that Esc ended is over by then, with the tasks that ended, as [`Req::Interrupted`].
    /// The review marks and the counts stay, as the lead idles while its subagents work.
    Idle(Vec<String>),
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

/// What a tool call did to the tasks that run beside the turn ([`Req::PostTool`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    Same,
    /// It started this one.
    Began(Behind),
    /// It left the agent with this id running, a teammate or a subagent in the background.
    Named(String, Kind),
    /// It ended the one with this id.
    Ended(String),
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

/// The ask a PermissionRequest leaves (#1330, #1403, #1489): who asked, and the tool by
/// [`crate::hook::subs::asked`], the text `@panestate_msg` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub caller: Caller,
    pub text: String,
    /// [`crate::hook::subs::call_mark`]
    pub call: String,
}

/// The pane's open asks (#3477), the oldest first, each `<agent>/<text>/<mark>|`, with no agent for the main thread. The mark is
/// [`crate::hook::subs::call_mark`]'s. Agent and text are
/// plain ([`crate::hook::subs::plain_id`], [`crate::hook::subs::asked`]), so neither holds a `|`, a `/` or a format. A
/// PermissionRequest adds one, and only [`ends`] says what goes. An entry that goes may leave its `|`.
pub(crate) const ASKS_OPEN: &str = "@panestate_ask";

/// Set where a refused ask ends, until the turn is over: by its batch, or by the mod's `input-ended`. Esc on an ask ends the turn and
/// fires both, in any order, and `input-ended` ends such a turn by this.
pub(crate) const REFUSED: &str = "@cockpit_refused";

/// The writes of PermissionRequest's ask on `pane`, each a tmux command that ends with tmux's `;`, ahead of the pane's own part
/// in the one call. An agent whose id the plain rule refuses (#1487) gives no entry, and its text shows while there is none.
/// With no tool nothing is written, so a notification's text stays. Each set carries -q, so a cut option name loses that
/// set alone and not the state after it (#1450). A list past 2500 bytes takes no more, well inside what tmux's client takes.
fn ask_writes(pane: &str, ask: &Option<Ask>) -> Vec<String> {
    let Some(a) = ask else {
        return Vec::new();
    };
    let when = |test: &str, body: &str| ["if-shell", "-F", "-t", pane, test, "", body, ";"].map(String::from);
    let id = match &a.caller {
        Caller::Main => "",
        Caller::Agent(id) => id,
        Caller::Refused => return when(OPEN, &format!("set-option -pq -t {pane} @panestate_msg '{}'", a.text)).into(),
    };
    let add = format!(
        "set-option -pqa -t {pane} {ASKS_OPEN} '{id}/{}/{}|' ; {}",
        a.text,
        a.call,
        shows(pane)
    );
    when(&format!("#{{e|>=:#{{n:{ASKS_OPEN}}},2500}}"), &add).into()
}

/// The clause that shows the oldest open ask, while there is one.
fn shows(pane: &str) -> String {
    format!("if -F -t {pane} '{OPEN}' {{ set-option -pqF -t {pane} @panestate_msg '#{{s~^[|]*[^|/]*/([^|/]*).*$~\\1~:{ASKS_OPEN}}}' }}")
}

/// The asks that `r` ends.
enum Ends {
    /// The oldest of one agent's asks with this text and mark, as `<agent>/<text>/<mark>`.
    One(String),
    /// Each ask of these patterns.
    All(Vec<String>),
}

/// The one place that says which asks a request ends, none for one that ends none of them alone. Off, an ended session and
/// a claude that is gone drop the whole list ([`ask_unset`]).
fn ends(r: &Req) -> Option<Ends> {
    let of = |id: &str| format!("{id}/[^|]*");
    let all = |c: &Caller| match c {
        Caller::Main => Some(Ends::All(vec![of("")])),
        Caller::Agent(id) => Some(Ends::All(vec![of(id)])),
        Caller::Refused => None,
    };
    match r {
        // the agent it stopped fires no hook of its own
        Req::PostTool(c, text, Task::Ended(id)) => {
            let own = if *c == Caller::Main { format!("/{text}") } else { of(id) };
            Some(Ends::All(vec![of(id), own]))
        }
        Req::PostTool(Caller::Main, text, _) => Some(Ends::One(format!("/{text}"))),
        Req::PostTool(Caller::Agent(id), text, _) => Some(Ends::One(format!("{id}/{text}"))),
        Req::Batch(c) => all(c),
        Req::AgentEnded(id) | Req::Wake(Some(id)) => Some(Ends::All(vec![of(id)])),
        Req::Stopped(over) | Req::Behind(_, _, over) | Req::Typed(over) | Req::Prompt(_, over) if !over.is_empty() => {
            Some(Ends::All(over.iter().map(|id| of(id)).collect()))
        }
        Req::Running | Req::Interrupted(_) | Req::InputEnded(_) => all(&Caller::Main),
        _ => None,
    }
}

/// The test of an open ask in the list.
const OPEN: &str = "#{m/r:[^|],#{@panestate_ask}}";

/// What `r` ends taken out of the list, ahead of its state's call, which then reads what is left. The list is read at the write, so an ask that came
/// since stays. The oldest that is left is shown, and the last one leaves its `|`, by which [`waited`] tells that there was one.
fn fewer(pane: &str, r: &Req) -> Vec<String> {
    let mut first = String::new();
    let left = match ends(r) {
        None => return Vec::new(),
        // a pattern of tmux can't hold a `:`, and a `.` or a `+` stands for itself in brackets
        Some(Ends::One(it)) => {
            let it = it.replace('.', "[.]").replace('+', "[+]").replace(':', ".");
            format!(
                "#{{?#{{m/r:^[|]*{it}[|],#{{{ASKS_OPEN}}}}},#{{s~^[|]*{it}[|]~|~:{ASKS_OPEN}}},#{{s~^(.+)[|]{it}[|]~\\1|~:{ASKS_OPEN}}}}}"
            )
        }
        Some(Ends::All(of)) => {
            let of = of.join("|");
            if matches!(r, Req::Batch(_) | Req::InputEnded(..)) {
                first = format!("if -F -t {pane} '#{{m/r:(^|[|])({of}),#{{{ASKS_OPEN}}}}}' {{ set-option -pq -t {pane} {REFUSED} 1 }} ; ");
            }
            format!("#{{s~(^|[|])({of})~~:{ASKS_OPEN}}}")
        }
    };
    let body = format!("{first}set-option -pqF -t {pane} {ASKS_OPEN} '{left}' ; {}", shows(pane));
    ["if-shell", "-F", "-t", pane, OPEN, &body, ";"].map(String::from).into()
}

/// The test of a state over a pane that waits: no ask is open any more. With `bare` also over a wait that had none,
/// as a notification leaves. Over any other state `test` decides.
fn waited(bare: bool, test: &str) -> String {
    let none = if bare { "1" } else { "#{?#{@panestate_ask},1,0}" };
    format!("#{{?#{{==:#{{@panestate}},needs-input}},#{{?{OPEN},0,{none}}},{test}}}")
}

/// Who calls a tool, as a tool event's payload names it by its own `agent_id` (#1403, #1487): the
/// main thread, an agent by its plain id, or an id the plain rule refuses, whose call ends no ask
/// of the list.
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
            "interrupted" => Req::Interrupted(Vec::new()),
            "input-ended" => Req::InputEnded(Vec::new()),
            "typed" => Req::Typed(Vec::new()),
            "turn-start" => Req::TurnStart,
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
/// option, the subagent count (#313), the turn's times and what ran behind it. An idle body keeps them.
pub fn ended_unset(pane: &str) -> String {
    [
        "@cockpit_review",
        "@cockpit_review_queued",
        "@cockpit_subs",
        TURN,
        BEHIND,
        MATES,
        QUIET,
        REFUSED,
    ]
    .map(|o| format!(" ; set-option -pqu -t {pane} {o}"))
    .concat()
}

/// The clauses that end the state of a pane whose claude is gone ([`Req::Gone`], [`Req::Left`]):
/// off's, an ended session's, what the claude set, and the claude's.
fn named_unset(pane: &str) -> String {
    // ahead of the claude's own unset, whose value it reads
    let role = OWNED
        .map(|(by, _)| agents_off(pane, by, &[CLAUDE_NOW.into()]))
        .map(|(when, drop)| format!(" ; if -F -t {pane} '{when}' {{ {drop} }}"))
        .concat();
    let named = ["@cockpit_claude_pid", "@cockpit_agent_cmd", PR].map(|o| format!(" ; set-option -pqu -t {pane} {o}"));
    off_unset(pane) + &ended_unset(pane) + &role + &named.concat()
}

/// A SessionEnd's folder clauses for `end`, each ending with tmux's `;`, ahead of off's guard, as
/// agent-state off wrote them (#323, #2116, #1817). [`End::Keep`] has none. A record drops
/// `@cockpit_dir` and `@cockpit_folder`, and no record drops them only when `@cockpit_dir` is
/// `@cockpit_cwd`, a test that reads 1 only when whole. Each of the two goes twice with -q in
/// either case ([`crate::data::twice_q`]), as tmux expands an option's name as a format: a cut name
/// failed a plain unset and exited the call 1, and with one -q unset it kept the ended claude's
/// folder while `@cockpit_cwd` still went, so the pane read that folder as set by hand and the next
/// claude recorded and restored it (#2774). Then `@cockpit_cwd`, the record and
/// `@cockpit_claude_pid` with `@cockpit_agent_cmd` go (#2711: a mark left behind would outlive the claude it names), and
/// the account mod's bill and marks with the claude that ends: no hook of the next claude writes
/// them again, and a loaded mark left behind would bill a new claude without the mod. Its draft
/// mark goes too (#2673): a `0` left behind would let auto mode restart a new claude without the
/// mod while it holds text a restart would lose. What its status line said of the pull request goes, as a new claude that has
/// not found it yet would seem to say that it is closed (#3439). An agent's name and description go with the claude that set them,
/// `me`, the mark of the one that ends (#3064).
fn end_part(pane: &str, end: &End, me: Option<&str>) -> Vec<String> {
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
    // by the ending claude's own mark: after a restart the pane can hold the next claude's already
    let who = me.map(|m| vec![m.to_string(), format!("{SANDBOX}{m}")]).unwrap_or_default();
    for (when, drop) in OWNED.map(|(by, _)| agents_off(pane, by, &who)) {
        c.extend(["if-shell", "-F", "-t", pane, &when, &drop, ";"].map(String::from));
    }
    for o in [
        "@cockpit_cwd",
        "@cockpit_dir_before",
        "@cockpit_claude_pid",
        "@cockpit_agent_cmd",
        PR,
    ]
    .into_iter()
    .chain(crate::data::MOD_RECORD)
    {
        c.extend(unset(o));
    }
    c
}

/// The call that sets the count option `opt` of `pane` to `n` only when it differs, or unsets it
/// at 0 only when it is set, as every set redraws. It ends with tmux's `;`.
/// Its test reads 1 only when the count already holds, read whole, so a cut test writes. tmux
/// expands the option name as a format, and a cut reads it as "": without -q that set fails and
/// drops what follows (#2774). So the set carries -q and
/// is tested again after it, and made once more when the count does not hold. One pause cuts one
/// expansion, so a cut set leaves its retest to write, and an uncut one makes no second set. Do not
/// drop the -q or the retest. The -q also hides a pane gone before the call, the hook's own or the
/// request's, which has no count to keep.
fn count(pane: &str, opt: &str, n: u32) -> Vec<String> {
    kept(pane, opt, &if n > 0 { n.to_string() } else { String::new() })
}

/// [`count`]'s write for a value that needs no quote, `want`, which an empty one unsets.
fn kept(pane: &str, opt: &str, want: &str) -> Vec<String> {
    let set = if want.is_empty() {
        format!("set-option -pqu -t {pane} {opt}")
    } else {
        format!("set-option -pq -t {pane} {opt} {want}")
    };
    let holds = format!("#{{?#{{==:#{{{opt}}},{want}}},1,0}}");
    let body = format!("{set} ; if -F -t {pane} '{holds}' {{}} {{ {set} }}");
    ["if-shell", "-F", "-t", pane, holds.as_str(), "", body.as_str(), ";"]
        .map(String::from)
        .into()
}

/// A Stop's writes ahead of its state: `@cockpit_subs`, the subagents in flight (#313), then [`BEHIND`], `record`. Each ends with tmux's
/// `;`. The record goes as an argument of its own, never into a command or a format, as it holds an agent's words.
fn counts(pane: &str, subs: u32, record: &str) -> Vec<String> {
    let set: Vec<String> = match record {
        "" => ["set-option", "-pqu", "-t", pane, BEHIND].map(String::from).into(),
        _ => argv(&["set-option", "-pq", "-t", pane, BEHIND], record),
    };
    count(pane, "@cockpit_subs", subs)
        .into_iter()
        .chain(set)
        .chain([";".into()])
        .collect()
}

/// `words` and then `value`, whose trailing `;` tmux would read as a command's end.
fn argv(words: &[&str], value: &str) -> Vec<String> {
    words.iter().map(|w| w.to_string()).chain([semi_esc(value.to_string())]).collect()
}

/// The turn's start for [`TURN`], as a format, with no end. With `on`, a turn that runs, or that left
/// something running and goes on now, keeps its start.
fn begun(now: Option<u64>, on: bool) -> String {
    let now = now.map_or("-".into(), |n| n.to_string());
    if !on {
        return format!("{now} -");
    }
    format!(
        "#{{?#{{&&:#{{m/r:^[0-9]+ ,#{{{TURN}}}}},#{{||:#{{==:#{{@panestate}},behind}},#{{m:* -,#{{{TURN}}}}}}}}},#{{s/ .*//:{TURN}}},{now}}} -"
    )
}

/// The turn's end for [`TURN`], as a format.
fn over(now: Option<u64>) -> String {
    let now = now.map_or("-".into(), |n| n.to_string());
    format!("#{{?#{{m/r:^[0-9]+ ,#{{{TURN}}}}},#{{s/ .*//:{TURN}}},-}} {now}")
}

/// [`TURN`]'s write of the format `value`, ahead of a guard, as a turn starts or ends. It ends with tmux's `;`.
fn turn_write(pane: &str, value: &str) -> Vec<String> {
    let w = ["set-option", "-pqF", "-t", pane, TURN, value, ";"];
    w.into_iter()
        .chain(["set-option", "-pqu", "-t", pane, REFUSED, ";"])
        .map(String::from)
        .collect()
}

/// The state of a pane whose subagent or teammate works, as a format: running while the lead's own turn
/// runs or nobody saw its end, else behind, or done with nothing left in [`BEHIND`]. So a teammate's calls
/// never make a lead run that has ended its turn.
const AFTER: &str = "#{?#{m:* [0-9]*,#{@cockpit_turn}},#{?#{@cockpit_behind},behind,done},running}";

/// Room for one more entry in [`BEHIND`], well inside what tmux's client takes.
const ROOM: &str = "#{e|<:#{n:@cockpit_behind},2500}";

/// The value of [`BEHIND`] with `line` at its end, as a format. With no [`ROOM`] the oldest entry goes for it, and the
/// record says how many are left out.
fn added(line: &str) -> String {
    let n = format!("#{{?#{{m:more *,#{{{BEHIND}}}}},#{{s/^more - - ([0-9]+).*$/\\1/:{BEHIND}}},0}}");
    let rest = format!("#{{s/^[|]?(more [^|]*[|])?[^|]*//:{BEHIND}}}");
    format!("#{{?{ROOM},#{{{BEHIND}}},more - - #{{e|+:1,{n}}}{rest}}}|{line}")
}

/// `b` added to [`BEHIND`], for the Stop to find its start. Its id is plain, as it goes into a format. It ends with tmux's `;`.
fn began(pane: &str, b: &Behind) -> Vec<String> {
    ["set-option", "-pqF", "-t", pane, BEHIND, &added(&b.line()), ";"]
        .map(String::from)
        .into()
}

/// The agent `id` of the type `ty` added to [`BEHIND`], unless it is there. One of
/// [`MATES`] is a teammate, and so is one that starts after the lead's turn. Any other is a call until its result
/// names it ([`agent_named`]). `id` and `ty` are plain, as both go into a format.
fn agent_began(pane: &str, id: &str, ty: &str, now: Option<u64>) -> Vec<String> {
    let now = now.map_or("-".into(), |n| n.to_string());
    let mate = format!("#{{||:#{{m:* [0-9]*,#{{{TURN}}}}},#{{m:* {id} *,#{{{MATES}}}}}}}");
    let line = added(&format!("#{{?{mate},teammate,call}} {now} {id} {ty}"));
    let test = format!("#{{!:#{{m:* {id} *,#{{{BEHIND}}}}}}}");
    let set = format!("set-option -pqF -t {pane} {BEHIND} '{line}'");
    ["if-shell", "-F", "-t", pane, &test, &set, ";"].map(String::from).into()
}

/// The agent `id` is of the kind `kind`, as the result of the call that started it says. The hook of its start may
/// come after this one, so an entry that is not there yet is added. A teammate's id goes into [`MATES`].
fn agent_named(pane: &str, id: &str, kind: Kind, now: Option<u64>) -> Vec<String> {
    let (now, word) = (now.map_or("-".into(), |n| n.to_string()), kind.word());
    let there = format!("#{{m:* {id} *,#{{{BEHIND}}}}}");
    let set = format!("set-option -pqF -t {pane} {BEHIND} '#{{s/(^|[|])call ([0-9+-]+ {id} )/\\1{word} \\2/:{BEHIND}}}'");
    let add = format!("set-option -pqF -t {pane} {BEHIND} '{}'", added(&format!("{word} {now} {id} ")));
    let mut c: Vec<String> = ["if-shell", "-F", "-t", pane, &there, &set, &add, ";"].map(String::from).into();
    if kind == Kind::Teammate {
        let known = format!("#{{m:* {id} *,#{{{MATES}}}}}");
        let set = format!("set-option -pqa -t {pane} {MATES} ' {id} '");
        c.extend(["if-shell", "-F", "-t", pane, &known, "", &set, ";"].map(String::from));
    }
    c
}

/// The task `id`, a plain id, taken out of [`BEHIND`] by tmux itself, so two hooks at once lose nothing. It ends
/// with tmux's `;`.
fn dropped(pane: &str, id: &str) -> Vec<String> {
    let set = format!("#{{s/(^|[|])[a-z]+ [0-9+-]+ {id} [^|]*//:{BEHIND}}}");
    ["set-option", "-pqF", "-t", pane, BEHIND, &set, ";"].map(String::from).into()
}

/// The test of the teammate `id` alone in [`BEHIND`]. Its end leaves nothing to wait for. A subagent's
/// end wakes the lead, so the pane stays in `behind` until that turn.
fn last_mate(id: &str) -> String {
    format!("#{{m/r:^[|]?teammate [0-9+-]+ {id} [^|]*$,#{{{BEHIND}}}}}")
}

/// What [`ended_tasks`] reads of a pane, in its order.
macro_rules! tasks_read {
    () => {
        "#{@cockpit_transcript}\u{1f}#{@cockpit_turn}\u{1f}#{@cockpit_behind}"
    };
}
pub(crate) use tasks_read;

/// The ids in [`BEHIND`] whose end the session's transcript holds, from `read`, a pane's [`tasks_read`]. No hook
/// tells of a task that ends during a turn, and a turn that Esc ends has no Stop with the list of what runs.
pub(crate) fn ended_tasks(read: &str) -> Vec<String> {
    let mut f = read.splitn(3, '\u{1f}');
    let (path, turn, behind) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
    let held = crate::behind::parse(behind);
    if held.is_empty() {
        return Vec::new();
    }
    let start = crate::behind::turn(turn).0.unwrap_or(0);
    let roots = crate::data::transcript::roots(&crate::data::accounts::listed());
    let ended = crate::data::transcript::ended_tasks(&roots, path, start);
    let over = |b: &crate::behind::Behind| ended.iter().any(|(id, at)| *id == b.id && b.over(*at));
    held.into_iter().filter(over).map(|b| b.id).collect()
}

/// The writes of a turn's end that no Stop tells of, Esc's, over a pane that `when` names: the turn's end, then [`BEHIND`]
/// without the agents the turn waited for, which Esc ends, and without the tasks `ended`.
fn turn_cut(pane: &str, when: &str, now: Option<u64>, ended: &[String]) -> Vec<String> {
    let ids: String = ended.iter().map(|i| format!("|[a-z]+ [0-9+-]+ {i} ")).collect();
    let body = format!(
        "{} ; set-option -pqF -t {pane} {BEHIND} '#{{s/(^|[|])(call {ids})[^|]*//:{BEHIND}}}'",
        over_set(pane, now)
    );
    guard(pane, when, &quoted(&body)).into_iter().chain([";".into()]).collect()
}

/// The body of that end: `behind` for what is left, else off's.
fn cut_off(pane: &str) -> String {
    format!(
        "if -F -t {pane} '#{{{BEHIND}}}' {{ set-option -pq -t {pane} @panestate behind }} {{ {} }}",
        off_unset(pane)
    )
}

/// The panes that a Notification at idle sets off.
const IDLE_WHEN: &str = "#{?#{m/r:^(done|behind|needs-input|error)$,#{@panestate}},0,1}";

/// The test of a pane in `behind` with nothing left there.
const EMPTIED: &str = "#{&&:#{==:#{@panestate},behind},#{==:#{@cockpit_behind},}}";

/// With the env scrub on a hook sees no config dir, so its pane is polled on the default dir's
/// agents (#1429).
pub const SCRUB_MSG: &str =
    "with CLAUDE_CODE_SUBPROCESS_ENV_SCRUB on the hooks see no CLAUDE_CONFIG_DIR so their panes are polled on the default dir";
/// A config dir with a control character is not recorded (#685).
pub const CFG_BAD: &str = "a config dir with a control character is not used: its pane is polled on the default dir";
/// The pane's @cockpit_cfg_unseen for a dir not recorded (#1996).
/// [`crate::poll::ensure`] takes [`CFG_BAD`] back once no pane holds it.
pub const CFG_BAD_MARK: &str = "bad";
/// The pane's @cockpit_cfg_unseen for a claude with a key or token of its own (#3408). Its dir is recorded, and is not the
/// account that pays.
pub const LOGIN_MARK: &str = "key";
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

/// What the pane's own part reads from the hook's environment (#2112): the config dir, whether
/// Claude Code's env scrub is on, and whether its claude logs in with a key or token of its own
/// ([`own_login`](crate::data::accounts::own_login)).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Own {
    pub config: Config,
    pub scrub: bool,
    pub login: bool,
}

impl Own {
    /// `config` is `CLAUDE_CONFIG_DIR`, and `scrub` `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`, on as lib/hook.sh's
    /// scrub_on reads it: 1, true, yes or on, in any case, with the spaces around it trimmed. The hook adds `login`.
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
        Own {
            config,
            scrub,
            login: false,
        }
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
/// - the config dir recorded and `@cockpit_cfg_any` set, or unset
///   with none, and [`CFG_BAD`] said for a dir that cannot be one;
/// - the scrub's note: [`SCRUB_MSG`] into an empty `@cockpit_poll_err` with the scrub on and no dir,
///   else that message taken back, by the poller's own rules ([`crate::poll`]);
/// - `@cockpit_cfg_unseen`: `1` when the scrub hid the dir, `bad` for a dir not recorded, `key` for a login of the claude's
///   own, else unset.
pub fn own_part(pane: &str, own: &Own, now: u64) -> Vec<String> {
    let unset: String = JOB_MARKS.iter().map(|j| format!("set-option -pqu -t {pane} {j} ; ")).collect();
    let fg = ["#{?#{@cockpit_fg},0,1}".to_string(), format!("{unset}{}", fg_set(pane, now))];
    own_part_with(pane, own, &unview(pane), &fg)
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
    own_part_with(pane, own, &view, &unfg(pane))
}

/// [`own_part`] with `view` and `fg`, the test and the command of its agent-view clause and of its
/// `@cockpit_fg` clause: [`unview`] and the session's set for a hook of a live session,
/// [`unview`] and [`unfg`] for a SessionEnd, and the agent view's for a relay ([`view_part`]).
fn own_part_with(pane: &str, own: &Own, view: &[String; 2], fg: &[String; 2]) -> Vec<String> {
    let config = &own.config;
    let w = |v: &[&str]| v.iter().map(|s| s.to_string()).chain([";".to_string()]).collect::<Vec<_>>();
    let mut c = w(&["if-shell", "-F", "-t", pane, &view[0], &view[1]]);
    c.extend(w(&["if-shell", "-F", "-t", pane, &fg[0], &fg[1]]));
    match config {
        Config::Dir(d) => {
            c.extend(w(&["set-option", "-pq", "-t", pane, "@cockpit_cfg", d]));
            c.extend(w(&["set-option", "-gq", "@cockpit_cfg_any", "1"]));
        }
        Config::None => c.extend(w(&["set-option", "-pqu", "-t", pane, "@cockpit_cfg"])),
        Config::Bad => {
            c.extend(w(&["set-option", "-pqu", "-t", pane, "@cockpit_cfg"]));
            c.extend(w(&["set-option", "-gq", "@cockpit_poll_err", CFG_BAD]));
        }
    }
    let hid = own.scrub && *config == Config::None;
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
        _ if own.login => LOGIN_MARK,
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
/// SessionStart's, a SessionEnd's and a Notification's needs-input and idle, whose agent-state
/// lines wrote it before #2112 moved them into this hook (#2400). TeammateIdle's wake writes none, as #2399 ruled (its Q1), nor does
/// the agent view's relay, which writes the view part
/// instead ([`own_call`]). A request writes none whatever it is ([`request()`]).
fn owns(r: &Req) -> bool {
    matches!(
        r,
        Req::Prompt(..)
            | Req::SubagentStart(..)
            | Req::PreTool(_)
            | Req::PostTool(..)
            | Req::Batch(_)
            | Req::Typed(_)
            | Req::Asked(_)
            | Req::Failed(_)
            | Req::Stopped(_)
            | Req::Behind(..)
            | Req::Off(_)
            | Req::Own
            | Req::Ended(..)
            | Req::Notice(_)
            | Req::Idle(_)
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
    if let Req::Ended(e, _, me) = &r {
        return own_part_with(pane, own, &unview(pane), &unfg(pane))
            .into_iter()
            .chain(end_part(pane, e, me.as_deref()))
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
    if let Req::Own = r {
        let mut c = own_part(pane, own, now);
        c.pop();
        return c;
    }
    let fg = format!(" ; {}", fg_set(pane, now));
    let ask = match &r {
        Req::Asked(a) => ask_writes(pane, a),
        Req::Notice(m) => msg_writes(pane, m),
        _ => Vec::new(),
    };
    ask.into_iter()
        .chain(own_part(pane, own, now))
        .chain(call_with(pane, &r, Some(now), &fg, mark))
        .collect()
}

/// The request `r`'s call for `pane`, with `now` the unix second for needs-input's stamp, none for a
/// clock before 1970. It is agent-state's call for the hook verb of the same name with no payload,
/// byte for byte, which the pin rows hold, for each verb a hook still sends.
/// - running is refused when the pane already reads running, and drops the review mark, as entering
///   running means a turn started. wake lifts done, or no state, to running and keeps the mark.
///   turn-start lifts done, error or no state to running and drops the mark (#2799).
///   Prompt is running after the turn's new start. A SubagentStart and an agent's calls give the
///   pane [`AFTER`]'s state instead ([`runs_after`]).
/// - Over an open ask each of them writes its state only when the asks it ends are the last ones ([`ends`],
///   [`waited`]). Else they alone go ([`fewer`], #3477).
/// - needs-input is the poller's call ([`needs_call`]): refused when already waiting, with the
///   stamp. A Notification's Notice is that call too.
/// - A Notification's Idle is off's unset, refused on done, needs-input and error, and while a task
///   still runs behind the turn (#1561).
/// - error is refused on error and needs-input, and done on done, needs-input and error (#1331).
///   Both, and behind, first write the turn's end, and done and behind the counts ([`counts`]).
/// - off runs from any state and ends the session: [`off_unset`] and [`ended_unset`].
///   interrupted runs from any state too, with off's idle body, so the marks and counts stay
///   (#1330). input-ended is interrupted's, only over needs-input with an open ask of the main
///   thread (#1332, #1403).
/// - Every state but needs-input clears the stamp, and every one that leaves a turn or ends it
///   (running, wake, turn-start, off, interrupted, input-ended, idle) drops the asks.
///
/// `mark` is the state write's place among the marked calls of its tmux call ([`mark_clause`],
/// #2719), none for no mark.
pub fn request_call(pane: &str, r: Req, now: Option<u64>, mark: Option<usize>) -> Vec<String> {
    call_with(pane, &r, now, "", mark.map(|at| Mark { at, held: None }))
}

/// The test of a running over a pane that does not wait.
const RUNS: &str = "#{!=:#{@panestate},running}";

/// [`RUNS`] for a call of a subagent or a teammate, whose state is [`AFTER`]'s: only one that is not there yet. Past the
/// lead's turn it leaves an error, and never says done.
fn runs_after() -> String {
    let is = |w: &str| format!("#{{==:{AFTER},{w}}}");
    format!(
        "#{{&&:#{{!=:#{{@panestate}},{AFTER}}},#{{||:{},#{{&&:{},#{{!=:#{{@panestate}},error}}}}}}}}",
        is("running"),
        is("behind")
    )
}

/// The test of an `input-ended`: it or a batch has ended a refused ask in this turn.
const INPUT_OVER: &str = "#{&&:#{m/r:^(needs-input|running)$,#{@panestate}},#{@cockpit_refused}}";

/// [`request_call`] with `more`, clauses that each start with tmux's ` ; `, at the end of its
/// guarded body, before the tail: [`own_call`]'s `@cockpit_fg` refresh, written only with a state
/// change, as agent-state wrote it. NeedsInput, a PermissionRequest's Asked and a Notification's
/// Notice are needs-input's call ([`needs_call`]), with `more` in it. A state set's body has
/// `mark`'s line ([`mark_clause`]), and a call sent again is its guarded call alone ([`resend`]).
fn call_with(pane: &str, r: &Req, now: Option<u64>, more: &str, mark: Option<Mark>) -> Vec<String> {
    let set = |w: &str| format!("set-option -pq -t {pane} @panestate {w}{}", mark_clause(pane, mark));
    // the first call of one sent again has emptied the list already
    let waited = |bare: bool, test: &str| waited(bare || mark.is_some_and(|m| m.held.is_some()), test);
    let (when, mut body): (String, String) = match r {
        Req::NeedsInput | Req::Asked(_) | Req::Notice(_) | Req::Relayed { msg: Some(_), .. } => {
            return needs_call(pane, now, more, mark);
        }
        Req::Relayed { msg: None, .. } | Req::Own => return Vec::new(),
        Req::Recount => return recount_call(pane),
        Req::Behind(..) => (waited(false, "#{?#{m/r:^(behind|error)$,#{@panestate}},0,1}"), set("behind")),
        // its own start is written ahead of the guard
        Req::Prompt(..) => (waited(true, RUNS), unreviewed(pane, set("running"))),
        // the hooks of one turn come in any order, so a batch says nothing of a pane that does not wait
        Req::Batch(Caller::Main) => (waited(false, "0"), running(pane, mark, now)),
        Req::Batch(_) | Req::Typed(_) => (waited(false, "0"), after(pane, AFTER, mark, now)),
        Req::Running | Req::PreTool(Caller::Main) | Req::PostTool(Caller::Main, ..) => (waited(true, RUNS), running(pane, mark, now)),
        Req::SubagentStart(..) | Req::PreTool(_) | Req::PostTool(..) => (waited(true, &runs_after()), after(pane, AFTER, mark, now)),
        Req::Wake(_) => (
            waited(false, "#{?#{@panestate},#{m/r:^(done|behind)$,#{@panestate}},1}"),
            format!("{} ; {}", turn_set(pane, now), set("running")),
        ),
        Req::TurnStart => (
            "#{?#{@panestate},#{m/r:^(done|error|behind)$,#{@panestate}},1}".into(),
            running(pane, mark, now),
        ),
        Req::Error | Req::Failed(_) => ("#{?#{m/r:^(error|needs-input)$,#{@panestate}},0,1}".into(), set("error")),
        // `done` says that nothing runs behind it (#3482), and a request with no payload knows that only from the record
        Req::Done => (
            waited(false, DONE_WHEN),
            format!("if -F -t {pane} '#{{{BEHIND}}}' {{ {} }} {{ {} }}", set("behind"), set("done")),
        ),
        // what a notification alone told of is the main thread's
        Req::Stopped(_) => (waited(true, DONE_WHEN), set("done")),
        Req::Killed(_) => (EMPTIED.into(), set("done")),
        Req::AgentEnded(id) => {
            let last = last_mate(id);
            let state = format!("#{{?{last},done,{AFTER}}}");
            (
                waited(false, &format!("#{{&&:#{{==:#{{@panestate}},behind}},{last}}}")),
                after(pane, &state, mark, now),
            )
        }
        Req::Off(_) | Req::Ended(..) => ("1".into(), off_unset(pane) + &ended_unset(pane)),
        Req::Gone(m) | Req::Left(m) => (format!("#{{==:#{{@cockpit_claude_pid}},{m}}}"), named_unset(pane)),
        Req::Idle(_) => (IDLE_WHEN.into(), cut_off(pane)),
        Req::Interrupted(..) => (waited(true, "1"), cut_off(pane)),
        Req::InputEnded(..) => (waited(false, INPUT_OVER), cut_off(pane)),
    };
    body += &since_clear(pane);
    if !matches!(r, Req::Error | Req::Failed(_) | Req::Killed(_)) {
        body += &ask_unset(pane);
    }
    body += more;
    // what the turn and the work behind it have changed
    let mut work: Vec<String> = match r {
        Req::Done => turn_cut(pane, DONE_WHEN, now, &[]),
        Req::Stopped(_) => counts(pane, 0, "").into_iter().chain(turn_write(pane, &over(now))).collect(),
        Req::Behind(subs, record, _) => counts(pane, *subs, record)
            .into_iter()
            .chain(turn_write(pane, &over(now)))
            .collect(),
        Req::Error | Req::Failed(_) => turn_write(pane, &over(now)),
        Req::Prompt(woken, _) => turn_write(pane, &begun(now, *woken)),
        Req::SubagentStart(id, ty) if !id.is_empty() => agent_began(pane, id, ty, now),
        Req::PostTool(_, _, Task::Began(b)) => began(pane, b),
        Req::PostTool(_, _, Task::Named(id, kind)) => agent_named(pane, id, *kind, now),
        Req::PostTool(_, _, Task::Ended(id)) | Req::Wake(Some(id)) => dropped(pane, id),
        Req::Killed(ids) => ids.iter().flat_map(|id| dropped(pane, id)).collect(),
        Req::AgentEnded(id) => dropped(pane, id),
        // the turn is over also where an agent's ask stays open
        Req::Idle(ended) => turn_cut(pane, IDLE_WHEN, now, ended),
        Req::Interrupted(ended) => turn_cut(pane, "1", now, ended),
        Req::InputEnded(ended) => turn_cut(pane, INPUT_OVER, now, ended),
        _ => Vec::new(),
    };
    // the call of the state sent after Left's ends in the tail, and two pass tmux's limit ([`alone`]). The sums count by `work`
    // too, also of a pane whose state stays, so a call with some has them last, outside the guard, and only there
    let last = !work.is_empty() && mark.is_none_or(|m| m.held.is_none());
    let sums_in = if last || matches!(r, Req::Left(_)) {
        String::new()
    } else {
        tail(pane)
    };
    let mut body = quoted(&body) + &sums_in;
    if matches!(r, Req::Killed(_)) {
        // last, and inside the guard, as the done may be refused: [`end_held`] reads it
        body += &format!(" ; display-message -p -t {pane} ran");
    }
    if let Some(held) = mark.and_then(|m| m.held) {
        return resend(pane, &when, held, &body);
    }
    let call = match r {
        Req::Gone(_) | Req::Left(_) | Req::Killed(_) | Req::AgentEnded(_) => guard_whole(pane, &when, &body),
        _ => guard(pane, &when, &body),
    };
    // its tests read the mark, so it goes after them
    let call: Vec<String> = match r {
        Req::Idle(_) | Req::Interrupted(..) | Req::InputEnded(..) => {
            let unset = [";", "set-option", "-pqu", "-t", pane, REFUSED].map(String::from);
            call.into_iter().chain(unset).collect()
        }
        _ => call,
    };
    let resum: Vec<String> = if last {
        [";", "if-shell", "-F", "1", &sums(pane)].map(String::from).into()
    } else {
        Vec::new()
    };
    // the asks that end go first, as each test after it reads what is left. A Stop's are sent ahead ([`send_with`])
    let over = match r {
        Req::Stopped(_) | Req::Behind(..) => Vec::new(),
        _ => fewer(pane, r),
    };
    let all: Vec<String> = match r {
        Req::Off(Some(b)) | Req::Ended(_, Some(b), _) => call.into_iter().chain([";".into()]).chain(buffer_drop(pane, "1", b)).collect(),
        Req::Gone(_) | Req::Left(_) => queued_drop(pane, &when).into_iter().chain(call).collect(),
        // its entry goes after the test that asks for it
        Req::AgentEnded(_) => {
            work.pop();
            call.into_iter().chain([";".into()]).chain(work).chain(resum).collect()
        }
        _ => work.into_iter().chain(call).chain(resum).collect(),
    };
    over.into_iter().chain(all).collect()
}

/// The global options a start of auto mode needs: the switch, and the command cockpit.tmux
/// publishes, quoted for sh. Either unset starts nothing ([`auto_cmd`]).
pub(crate) const AUTO_OPTS: [&str; 2] = ["@cockpit_switch", "@cockpit_state_cmd"];

/// agent-state's command when auto mode may be on: both of [`AUTO_OPTS`]' values `o` are set.
/// cockpit-tui's `accounts auto` reads whether the switch says auto.
pub(crate) fn auto_cmd(o: &[String]) -> Option<&str> {
    (!o[0].is_empty() && !o[1].is_empty()).then_some(o[1].as_str())
}

/// Auto mode at the end of a turn of the pane's own claude (#1604): tmux runs `account-auto` for
/// `pane` by agent-state's command `cmd` ([`auto_cmd`]), with `limit` when the turn failed on its
/// rate limit ([`crate::data::start_job`], #2955). It comes in a call after the state's write, as
/// cockpit-tui's `accounts auto` reads that state, and whether the pane's account is closed. A write
/// tmux did not answer in time may still land, so it comes after that too. That
/// verb tests the pane again in the restart's own call ([`crate::data::when_no_draft`]), so a turn
/// begun since keeps its claude, and a second start moves nothing more.
pub(crate) fn auto_start(cmd: &str, pane: &str, limit: bool) -> Result<(), String> {
    crate::data::start_job(&format!("{cmd} account-auto {pane}{}", if limit { " limit" } else { "" })).map_err(|e| {
        e.named_as(&format!("auto mode's start for {pane}"), |e| {
            format!("auto mode did not start for {pane}: {e}")
        })
    })
}

/// Sends the poller's [`Req::Killed`] call `call` for `pane`, then starts auto mode when its guarded
/// body ran: any line of the answer says so, as an empty one is that line cut by tmux's format time
/// limit. No line is a guard that refused, and starts nothing. A call tmux did not answer in time
/// may still land and unset the ids, and no later tick would try again, so it starts auto mode too:
/// `accounts auto` reads the pane itself. The options are read first, so a tmux that gives none
/// leaves the ids for the next tick. Why any of it failed comes back, for the log.
pub fn end_held(pane: &str, call: &[String]) -> Result<(), String> {
    let o = crate::data::global_options(&AUTO_OPTS)?;
    let late = match summed(call, false) {
        Ok(said) if said.lines().next().is_none() => return Ok(()),
        Ok(_) => None,
        Err(e @ WriteError::Late(_)) => Some(e.to_string()),
        Err(e) => return Err(e.to_string()),
    };
    both(late, auto_cmd(&o).map_or(Ok(()), |cmd| auto_start(cmd, pane, false)))
}

/// Why a state write may not have landed, and why auto mode did not start after it: either, or the
/// two in one line.
pub(crate) fn both(wrote: Report, started: Result<(), String>) -> Result<(), String> {
    match (wrote, started) {
        (None, started) => started,
        (Some(w), Ok(())) => Err(w),
        (Some(w), Err(s)) => Err(format!("{w}; {s}")),
    }
}

/// The test of a request that writes no state and only starts auto mode, the draft mark's two
/// (mods/cockpit-events/hooks/draft.js), or none for another word:
/// - `auto`, once the prompts the mark counted are gone with no turn started (#2806): the pane's
///   turn is over ([`TURN_OVER`]), as one may have started since.
/// - `retry`, once an edit empties the box of a pane auto mode left as spent (#2673): that, and the
///   pane's spent mark names its own claude ([`crate::data::SPENT_MINE`]), so no other mark or
///   claude starts a run.
fn auto_when(word: &str) -> Option<String> {
    match word {
        "auto" => Some(TURN_OVER.to_string()),
        "retry" => Some(format!("#{{&&:{TURN_OVER},{}}}", crate::data::SPENT_MINE)),
        _ => None,
    }
}

/// The request of [`auto_when`]'s test `when` for `pane`: the gate ([`gated`]), then the test and
/// the options in one read, asked again when tmux cut it, then [`auto_start`] when it reads 1.
fn auto_request(pane: &str, when: &str) -> Result<Sent, String> {
    if !gated(own_launch(pane))? {
        return Ok(Sent::Nested);
    }
    let test = format!("#{{pane_id}}\u{1f}#{{?{when},1,0}}");
    let (o, on, _) = crate::data::options_and_reads("auto request", &AUTO_OPTS, Some(pane), &[test.as_str()]).map_err(|f| f.why)?;
    if let Some(cmd) = auto_cmd(&o).filter(|_| crate::data::pane_answer(pane, &on[0]).as_deref() == Some("1")) {
        let started = auto_start(cmd, pane, false);
        if crate::data::replaced() {
            return Ok(Sent::Nested);
        }
        started?;
    }
    Ok(Sent::Written)
}

/// Done's guard: refused on done, needs-input and error (#1331).
const DONE_WHEN: &str = "#{?#{m/r:^(done|needs-input|error)$,#{@panestate}},0,1}";

/// #2806: a pane whose turn is over, done or error, as a tmux format: turn-start's lift, auto's
/// test ([`auto_when`]) and a hand restart ([`crate::data::when_no_draft`]) read it.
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

/// Running's body: the turn's start ([`begun`]), the state set, and the review mark dropped, as entering
/// running means a turn started. `mark`'s line follows the set ([`mark_clause`]).
fn running(pane: &str, mark: Option<Mark>, now: Option<u64>) -> String {
    let set = format!("set-option -pq -t {pane} @panestate running{}", mark_clause(pane, mark));
    format!("{} ; {}", turn_set(pane, now), unreviewed(pane, set))
}

/// `body` and the review mark dropped after it.
fn unreviewed(pane: &str, body: String) -> String {
    format!("{body} ; set-option -pqu -t {pane} @cockpit_review")
}

/// The body of an agent's call: the state of the format `state`, with [`running`]'s other writes when that is running.
fn after(pane: &str, state: &str, mark: Option<Mark>, now: Option<u64>) -> String {
    let started = unreviewed(pane, turn_set(pane, now));
    format!(
        "set-option -pqF -t {pane} @panestate '{state}'{} ; if -F -t {pane} '#{{==:#{{@panestate}},running}}' {{ {started} }}",
        mark_clause(pane, mark)
    )
}

/// [`TURN`]'s write inside a guarded body: a start for a turn that goes on.
fn turn_set(pane: &str, now: Option<u64>) -> String {
    format!("set-option -pqF -t {pane} {TURN} '{}'", begun(now, true))
}

/// [`TURN`]'s write inside a guarded body: its end.
fn over_set(pane: &str, now: Option<u64>) -> String {
    format!("set-option -pqF -t {pane} {TURN} '{}'", over(now))
}

/// How the claude nearest above a request on `pane` was started, when the request comes from the
/// pane's own process (TMUX_PANE is the pane), as agent-state asks it. None for a call on another
/// pane, which has no gate. The request's writes then speak for that claude ([`crate::data::speaks_for`]).
fn own_launch(pane: &str) -> Option<Launch> {
    std::env::var_os("TMUX_PANE").is_some_and(|p| p == pane).then(|| {
        crate::data::speaks_for(pane);
        crate::data::launch()
    })
}

/// Whether a request may write: the launch gate ([`acts`], #1992) on what [`own_launch`] found.
fn gated(launch: Option<Launch>) -> Result<bool, String> {
    launch.map_or(Ok(true), acts)
}

/// What a request did.
#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    /// tmux took its call. A guard that refused the transition inside it is no failure.
    Written,
    /// The launch gate found a nested claude, or tmux refused a replaced one's write
    /// ([`crate::data::replaced`], #3070), so nothing was written.
    Nested,
}

/// The request `r` for `pane`: the gate ([`gated`]), then [`send_with`]: the walk's words when it
/// cannot read a process, and tmux's when it refuses the call or gives no answer.
///
/// #2976: a state that the pane's own process sends with no claude above it is another agent's, as
/// codex's hooks send it. Where `@cockpit_claude_pid` names a claude that has ended, the same call
/// ends that one's state first ([`Req::Left`]), so the pane shows no more of it as the agent's. One
/// stopped behind the agent keeps its name. A read that fails sends nothing.
pub fn request(pane: &str, r: Req) -> Result<Sent, String> {
    let launch = own_launch(pane);
    let other = launch == Some(Launch::NoClaude) && sets(&r).is_some();
    if !gated(launch)? {
        return Ok(Sent::Nested);
    }
    let mut rs = Vec::new();
    if other {
        let row = tmux_said(&["display-message", "-p", "-t", pane, &format!("{} {NAMED}", claude_pane())])
            .map_err(|e| format!("the claude named on {pane} was not read: {e}"))?;
        if let Some(r) = named(row.trim_end_matches('\n')).filter(|r| left_behind(*r)) {
            rs.push(Req::Left(r[2].into()));
        }
    }
    let mut r = r;
    let read = |what: &'static str| {
        let (_, mut read, _) = crate::data::options_and_reads("task read", &[], Some(pane), &[what]).map_err(|f| f.why)?;
        Ok::<_, String>(read.swap_remove(0))
    };
    match &mut r {
        Req::Interrupted(ended) | Req::InputEnded(ended) => *ended = ended_tasks(&read(tasks_read!())?),
        Req::Typed(over) => *over = crate::hook::subs::over(&read(asks_read!())?, crate::hook::subs::Moment::Typed),
        _ => {}
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
    let left = !rs.is_empty();
    rs.push(r);
    let sent = send_with(pane, &[], rs, now, None);
    // the name went with the claude left behind, and a panel may be in front (#3064)
    if left {
        crate::name::window_looks(pane);
    }
    if crate::data::replaced() {
        return Ok(Sent::Nested);
    }
    sent?.map_or(Ok(Sent::Written), Err)
}

/// The pane writes `writes`, each a tmux command, then [`request_call`] for each state of `rs` on
/// `pane` that is not sent [`alone`], in their order, as one tmux call (#2398, #2112), sent
/// under `TMUX_WAIT` and `COCKPIT_READONLY`, then each state sent alone as a tmux call of its own, in order. With
/// `own`, the hook's pane is its own, with the dispatch's second, and a state that [`owns`] the
/// pane's own part is [`own_call`]'s. A write tmux refuses ends the list there. Each set and unset
/// of the sums ([`put`]) carries -q, so tmux refuses none of them for a pane gone since the event: a
/// state that sets `@panestate` says the pane is gone by its mark ([`settle`], #810), and one with
/// no mark (off, interrupted, input-ended, idle, a relayed agent_completed with no
/// text) writes nothing and usually says
/// nothing. Its plain -pu ([`off_unset`]) carries no -q, and with a client on another
/// pane tmux can still say "no such pane" there. Nothing to send
/// makes no call. When the first call fails, its words are the error, and no state sent alone is
/// sent. Each state that sets
/// `@panestate` ([`sets`]) carries a mark, its place in the call, which [`settle`] reads (#2719).
/// A write the marks say may not have landed ends nothing: the states sent alone still go, and the
/// first such [`Report`] comes back once they are sent.
pub fn send_with(
    pane: &str,
    writes: &[Vec<String>],
    rs: Vec<Req>,
    now: Option<u64>,
    own: Option<(&Own, u64)>,
) -> Result<Report, WriteError> {
    // Left's call has no tail, so the state after it goes in the same call, never seen half done
    let after_left = matches!(rs[..], [Req::Left(_), _]);
    let shown = ahead(&rs);
    let (lone, rs): (Vec<Req>, Vec<Req>) = rs.into_iter().partition(|r| !after_left && alone(r));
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
    // a Stop may end many, and its own call is near what tmux's client takes
    for r in marked.iter().filter(|r| matches!(r, Req::Stopped(_) | Req::Behind(..))) {
        let gone = fewer(pane, r);
        if !gone.is_empty() {
            sent(&gone[..gone.len() - 1], shown)?;
        }
    }
    if !argv.is_empty() {
        let said = sent(&argv, shown)?;
        for (at, r) in marked.iter().enumerate() {
            if let Some(why) = settle(pane, r, now, &said, at) {
                report.get_or_insert(why);
            }
        }
    }
    for r in lone {
        let mark = sets(&r).map(|_| 0);
        let said = sent(&request_call(pane, r.clone(), now, mark), shown)?;
        if let Some(why) = settle(pane, &r, now, &said, 0) {
            report = report.or(Some(why));
        }
    }
    Ok(report)
}

/// The state word `r`'s guarded call sets on `@panestate`, which its mark is read against (#2719):
/// running, error, done, behind or needs-input. None for the states that unset it (off, a session's end,
/// idle, interrupted, input-ended, gone and left, whose `-pu` with no `-q` fails the call on a cut) and
/// for those that set no state (the own part alone, a recount, a relay with no text).
fn sets(r: &Req) -> Option<&'static [&'static str]> {
    match r {
        Req::NeedsInput | Req::Asked(_) | Req::Notice(_) | Req::Relayed { msg: Some(_), .. } => Some(&["needs-input"]),
        Req::Running
        | Req::Prompt(..)
        | Req::PreTool(Caller::Main)
        | Req::PostTool(Caller::Main, ..)
        | Req::Batch(Caller::Main)
        | Req::Wake(_)
        | Req::TurnStart => Some(&["running"]),
        Req::SubagentStart(..) | Req::PreTool(_) | Req::PostTool(..) | Req::Batch(_) | Req::Typed(_) => {
            Some(&["running", "behind", "done"])
        }
        Req::Behind(..) => Some(&["behind"]),
        Req::Error | Req::Failed(_) => Some(&["error"]),
        Req::Done => Some(&["behind", "done"]),
        Req::Stopped(_) => Some(&["done"]),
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
            Some((s, true, _)) if want.contains(&s.as_str()) => return None,
            Some((s, false, _)) if s.is_empty() => {
                return Some(format!(
                    "tmux cut the state write of {pane} and its report, so it may not have landed"
                ));
            }
            Some((s, _, _)) => s,
        };
        if !["", "running", "behind", "needs-input", "done", "error"].contains(&shown.as_str()) {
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
        match sent(&call_with(pane, r, now, "", mark), ahead(std::slice::from_ref(r))) {
            Ok(said) => seen = mark_of(&said, 0, pane),
            Err(e) => return Some(e.to_string()),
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
fn sent(argv: &[String], ahead: bool) -> Result<String, WriteError> {
    summed(argv, ahead).map_err(|e| e.map_refused(|said| format!("tmux refused the call: {said}")))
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

/// A pane's process for [`left_behind`], as a tmux format: [`PANE_PID`], or [`RESTARTING`] while cockpit restarts the
/// claude there. That claude is gone, and its end is known only once the new one runs or its pane is dead.
pub fn claude_pane() -> String {
    format!("#{{?{},{RESTARTING},{PANE_PID}}}", crate::data::restarting!())
}

/// The call that ends the state of `pane` and drops its queued review, as a SessionStart does, for a restart that ends
/// the claude there. It leaves the sums to a [`recount`] after it: tmux takes 16 KB in one call, and the flags the
/// restart keeps need them.
pub fn ended_call(pane: &str) -> Vec<String> {
    let body = off_unset(pane) + &ended_unset(pane) + &since_clear(pane) + &ask_unset(pane);
    let off = guard(pane, "1", &quoted(&body));
    queued_drop(pane, "1").into_iter().chain(off).collect()
}

/// The command that deletes the buffer of the review queued for `pane` while `when` reads 1 and the pane still names
/// it, with the `;` after it.
fn queued_drop(pane: &str, when: &str) -> Vec<String> {
    let b = crate::hook::queued(pane);
    let test = format!("#{{?#{{==:#{{&&:{when},#{{==:#{{@cockpit_review_queued}},{b}}}}},1}},1,0}}");
    buffer_drop(pane, &test, &b).into_iter().chain([";".into()]).collect()
}

/// What [`left_behind`] asks of a pane, for one tmux read after its [`claude_pane`]. The server's pid ends
/// it, so a row that tmux's format time limit cut has none, and [`left_behind`] takes no live pane's
/// then. A dead pane's goes by its mark alone, which a cut leaves out or whole.
const NAMED: &str = "#{@cockpit_claude_pid} #{@cockpit_agent_cmd} #{pid}";

/// [`claude_pane`] and [`NAMED`]'s answer in [`left_behind`]'s order.
fn named(row: &str) -> Option<[&str; 4]> {
    let (row, server) = row.rsplit_once(' ')?;
    let mut f = row.splitn(3, ' ');
    Some([f.next()?, server, f.next()?, f.next()?])
}

/// #2711: the call that ends the state of `pane`, whose `@cockpit_claude_pid` is `row`'s mark, when that
/// claude is gone with no SessionEnd, as after a crash or a SessionEnd hook that was killed: the
/// mark, `pid:start` as the session hook writes it, names no process, or one with another start
/// time, as a pid the kernel handed on ([`left_behind`], which asks the tree of the pane's process
/// for its `@cockpit_agent_cmd`, or with none for an agent cockpit knows, where the mark is a
/// sandbox's). What runs in
/// the pane now is not asked (#3009): a clean exit takes the mark with it, and a new claude's
/// SessionStart and each prompt write its own. Only a new claude that lost both would lose its state
/// here. In a dead pane that tmux keeps open only the mark is asked. The call is off's ([`Req::Gone`]) with the sums, and its guard tests the mark again in the
/// server, so a new claude that wrote its own meanwhile keeps its state. None for a live mark, a pane that cockpit restarts, a
/// /proc that does not show a live pane's process under the tmux server, as a container's, a stat that
/// cannot be read for another reason, and a mark that is neither a sandbox's nor two runs of digits.
pub fn gone(pane: &str, row: [&str; 4]) -> Option<Vec<String>> {
    left_behind(row).then(|| call_with(pane, &Req::Gone(row[2].into()), None, "", None))
}

/// The poller's send of [`gone`]'s call. A call that fails is dropped, and the next tick finds the pane again.
pub fn end_gone(call: &[String]) {
    let _ = summed(call, false);
}

/// #1565: the call that takes the tasks of `pane` out of [`BEHIND`], its value `record`, that were killed, which
/// fires no hook, and the lines the poller logs. `notes` is its transcript's task notifications as (task id,
/// status), which the poller's scan read ([`crate::data::transcript::task_notes`]). Killed says the task ended, not
/// who ended it: a stop in /tasks and a kill of Claude Code's own write the same status. A subagent's own end wakes
/// the lead, so only the others are asked for. The lines are one per notification of another status for a task with
/// no killed one: it stays, and the poller logs it.
pub fn held_ended(pane: &str, record: &str, notes: &[(String, String)]) -> (Option<Vec<String>>, Vec<String>) {
    use crate::behind::Kind;
    use crate::hook::subs::plain;
    let held: Vec<Behind> = crate::behind::parse(record)
        .into_iter()
        .filter(|b| matches!(b.kind, Kind::Shell | Kind::Monitor))
        .collect();
    let killed = |i: &str| notes.iter().any(|(n, s)| n == i && s == "killed");
    let odd = notes
        .iter()
        .filter(|(n, _)| held.iter().any(|b| b.id == *n) && !killed(n))
        .map(|(n, s)| {
            let s = if plain(s) { s.as_str() } else { "that is not plain" };
            format!("{pane}: held task {n} has status {s}, which ends no hold")
        })
        .collect();
    let ids: Vec<String> = held.into_iter().map(|b| b.id).filter(|i| killed(i)).collect();
    ((!ids.is_empty()).then(|| call_with(pane, &Req::Killed(ids), None, "", None)), odd)
}

/// [`QUIET`]'s write on `pane` while its turn still runs, or its unset for none, with the sums and the boards' wake.
pub fn quiet(pane: &str, since: Option<u64>) {
    let set = match since {
        Some(t) => format!("set-option -pq -t {pane} {QUIET} {t}"),
        None => format!("set-option -pqu -t {pane} {QUIET}"),
    };
    let _ = summed(&guard(pane, "#{==:#{@panestate},running}", &(set + &tail(pane))), true); // the next tick writes again
}

/// The heal (#2711): [`gone`]'s call for each pane with a mark whose claude is gone, also one with no state, as before its first turn,
/// from one pane list. The sweep runs it, and so does the hook's dispatcher
/// at a turn's edge that woke no poller (crate::hook::dispatch). The list or each call that tmux refused or gave no answer to, in its words.
pub fn heal() -> Vec<String> {
    // tmux expands a -f filter apart from the row, and one its format time limit cut reads false: the pane is left
    // out of this list and the next heal sends its call. A live pane's row cut short sends nothing ([`NAMED`]), and the call's
    // guard clears only on a test that reads 1 whole in the server (guard_whole), so a cut never clears.
    let row = format!("#{{pane_id}} {} {NAMED}", claude_pane());
    let l = match tmux_said(&["list-panes", "-a", "-f", "#{@cockpit_claude_pid}", "-F", &row]) {
        Ok(l) => l,
        Err(e) => return vec![format!("tmux refused a call: list-panes: {e}")],
    };
    let mut refused = Vec::new();
    for (p, r) in l.lines().filter_map(|r| r.split_once(' ')) {
        let Some(c) = named(r).and_then(|r| gone(p, r)) else { continue };
        refused.extend(crate::msg::crashed(p).err());
        if let Err(e) = summed(&c, false) {
            refused.push(e.refused_as(|said| format!("tmux refused a call: {said}")));
        }
        crate::name::window_looks(p);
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

/// The sweep: first the [`heal`], then the formats' write, every window's sums, every session's gauge cells and the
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
        Err(TmuxError::Failed(_) | TmuxError::Cut(_) | TmuxError::Unreachable) => return Swept::Nothing,
    };
    let windows: Vec<&str> = listed.split_whitespace().collect();
    let Some(last) = windows.last() else {
        return Swept::Nothing;
    };
    let mut refused = heal();
    let mut clauses = vec![format!(" ; {}", defs())];
    clauses.extend(windows.iter().map(|&w| win_sums(w)));
    match tmux_said(&["list-sessions", "-F", "#{session_id}"]) {
        Ok(s) => clauses.extend(s.split_whitespace().map(|s| cells(&format!("'{s}'")))),
        Err(e) => refused.push(format!("tmux refused a call: list-sessions: {e}")),
    }
    clauses.push(fleet_sums(last));
    for b in batches(&clauses) {
        if let Err(e) = summed(&["if-shell", "-F", "1", &b[" ; ".len()..]].map(String::from), false) {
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
        && let Some(res) = (Req::of(v).map(|r| request(pane, r))).or_else(|| auto_when(v).map(|w| auto_request(pane, &w)))
    {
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
                "usage: cockpit-tui state recount %N | state sweep [SEQ] | state running|needs-input|error|done|off|interrupted|input-ended|typed|turn-start|auto|retry %N",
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
