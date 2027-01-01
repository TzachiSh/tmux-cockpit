//! review-gate's files in the state folder's `tmux-cockpit/review/` ([`Dir::Review`]): the key a
//! pane's rewake count and concession are named by, which the review-gate plugin reads and writes
//! at a Stop, and `cockpit-tui concede`, the write behind `review-gate --concede` (#52, #2112).
//! The buffer a queued review waits in has one name ([`queued`]), the one
//! scripts/lib/review-deliver.sh gives it, or a drain's copy of it ([`queued_named`]), and the
//! rewake cap one option ([`REWAKE_CAP`]).
use super::plan::Dir;

/// The tmux buffer a review queued for `pane` waits in: `cockpit-review-N`, N the pane's number,
/// the name scripts/lib/review-deliver.sh gives it (#2112). The drain compares the pane's
/// `@cockpit_review_queued` with it, or with a drain's copy of it that [`queued_named`] checked,
/// inside tmux, so no other value enters a command.
pub fn queued(pane: &str) -> String {
    format!("cockpit-review-{}", pane.strip_prefix('%').unwrap_or(pane))
}

/// The pane's queued buffer when `value`, its `@cockpit_review_queued`, names it ([`queued`]) or a
/// drain's copy of it: that name, `-drain-` and the drain's pid in digits, which review-gate's take
/// leaves the option naming (#2817). None for any other value, so no hand-set value reaches a
/// command (#2112). The drain takes from it, and a session's end and a SessionStart off delete it
/// by this name.
pub fn queued_named(pane: &str, value: &str) -> Option<String> {
    let name = queued(pane);
    let pid = value.strip_prefix(name.as_str()).and_then(|t| t.strip_prefix("-drain-"));
    let copy = pid.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    (value == name || copy).then(|| value.to_string())
}

/// The option that caps a /goal rewake chain: the turn ends at that many Stops sent back in a row
/// (#52, #2112). The dispatcher reads its global value in its one read.
pub const REWAKE_CAP: &str = "@cockpit_rewake_cap";

/// The most of a concession's line kept, in characters, as review-gate kept it (#52).
const MOST: usize = 400;

/// `pane` on the socket `tmux` names, TMUX's value or a socket path: the socket path, the field
/// before the first comma, with each `_` doubled and then each `/` as `_.`, then `-` and the pane's
/// number. Pane ids are per server, so the socket joins the name (#88), and the encoding is prefix
/// free. It names no file by itself: a pane number comes again with the next server on the socket
/// ([`key`], #3428).
pub fn socket_pane(tmux: &str, pane: &str) -> String {
    let sock = tmux.split(',').next().unwrap_or_default();
    let n = pane.strip_prefix('%').unwrap_or(pane);
    format!("{}-{n}", sock.replace('_', "__").replace('/', "_."))
}

/// The key of `pane` on the server `tmux` names, TMUX's value: [`socket_pane`], then `-` and the
/// server's pid, TMUX's second field. A pane id starts again at `%0` with each server, so without
/// the pid a concession would end a turn of the next server's pane of that number (#3428). The
/// pid alone, with no start time: `concede` runs in the agent's shell and review-gate in its hook,
/// one of them maybe in a sandbox with a /proc of its own, and both must get the same key from
/// TMUX. These files last one turn, and a concession an hour at most.
pub fn key(tmux: &str, pane: &str) -> String {
    let pid = tmux.split(',').nth(1).unwrap_or_default();
    format!("{}-{pid}", socket_pane(tmux, pane))
}

/// `cockpit-tui concede LINE`: the line, its first [`MOST`] characters, as the concession of the
/// pane the call runs in, `review/concede-<key>`, which ends that pane's next turn with the line as
/// the reason (#52). It prints what it did and exits 0, or says why it recorded nothing on stderr and
/// exits 1. The agent calls it through `review-gate --concede`, a foreground call, so a refusal is
/// said and never silent.
pub fn main(args: &[String]) -> i32 {
    let var = |k| std::env::var(k).ok();
    let (tmux, pane) = (var("TMUX"), var("TMUX_PANE"));
    let (state, home) = (var("XDG_STATE_HOME"), var("HOME"));
    match concede(args, tmux.as_deref(), pane.as_deref(), state.as_deref(), home.as_deref()) {
        Ok(()) => {
            crate::out::line("concession recorded; your next turn ends here, with that line as the reason");
            0
        }
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui concede: {why}; nothing recorded"));
            1
        }
    }
}

/// The concession's file in `review/` for the pane keyed `key` ([`key`]): written by `--concede`
/// ([`concede`]) and read by the review-gate plugin's arm, which ends that pane's next turn on it.
pub fn concede_name(key: &str) -> String {
    format!("concede-{key}")
}

/// The concession's write, checked in review-gate's order: the pane by cockpit-msg's rule
/// ([`crate::msg::in_pane`]), then the line, then the state folder by the one XDG rule
/// ([`crate::msg::state_root`]). `review/` is held to the store's private-folder rule
/// ([`crate::store::own_leaf`]): made 0700 when missing, refused with what to do when it is a link,
/// another user's or open to others. The file is replaced whole ([`crate::store::replace_file`]).
fn concede(args: &[String], tmux: Option<&str>, pane: Option<&str>, state: Option<&str>, home: Option<&str>) -> Result<(), String> {
    let pane = crate::msg::in_pane(tmux, pane)?;
    let line = match args {
        [l] if !l.is_empty() => l,
        [] | [_] => return Err("it needs a line saying what blocks the goal".into()),
        _ => return Err("it takes one line, as one argument".into()),
    };
    let dir = crate::msg::state_root(state, home)?.join(Dir::Review.name());
    crate::store::own_leaf(&dir, crate::store::euid())?;
    let name = concede_name(&key(tmux.unwrap_or_default(), &pane));
    let text: String = line.chars().take(MOST).collect();
    let tmp = dir.join(format!(".{name}.{}", std::process::id()));
    crate::store::replace_file(&dir, &tmp, &dir.join(&name), text.as_bytes())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}
