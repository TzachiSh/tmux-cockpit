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

/// The key of `pane` on the server `tmux` names, TMUX's value: its socket path, the field before
/// the first comma, with each `_` doubled and then each `/` as `_.`, then `-` and the pane's
/// number. Pane ids are per server, so the socket joins the key (#88), and the encoding is prefix
/// free.
pub fn key(tmux: &str, pane: &str) -> String {
    let sock = tmux.split(',').next().unwrap_or_default();
    let n = pane.strip_prefix('%').unwrap_or(pane);
    format!("{}-{n}", sock.replace('_', "__").replace('/', "_."))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::apply::tests::fixture;
    use std::os::unix::fs::PermissionsExt;

    const TMUX: &str = "/tmp/tmux-1000/default,123,0";

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// #88: the socket joins the key, with _ doubled before / becomes _., so two sockets that differ
    /// only in _ and / get two keys.
    #[test]
    fn the_key_is_the_socket_path_escaped_then_the_pane_number() {
        assert_eq!(key(TMUX, "%7"), "_.tmp_.tmux-1000_.default-7");
        assert_eq!(key("/a_b,1,0", "%1"), "_.a__b-1");
        assert_eq!(key("/a/b,1,0", "%1"), "_.a_.b-1");
        assert_ne!(key("/x_./y,1,0", "%1"), key("/x/_y,1,0", "%1"));
        assert_eq!(key("", "%3"), "-3");
    }

    /// #2112: a queued review's buffer is named by the pane's number.
    #[test]
    fn a_queued_review_is_named_by_its_pane_alone() {
        assert_eq!(queued("%7"), "cockpit-review-7");
        assert_eq!(queued("%12"), "cockpit-review-12");
        assert_eq!(queued_named("%7", "cockpit-review-7").as_deref(), Some("cockpit-review-7"));
        assert_eq!(queued_named("%7", "cockpit-review-70"), None);
        assert_eq!(queued_named("%7", ""), None);
    }

    /// #2817: a drain's copy of the pane's buffer, its name, -drain- and the drain's pid in digits,
    /// is named too, as review-gate's take leaves the option naming it. Any other tail is not.
    #[test]
    fn a_drains_copy_of_the_queued_buffer_is_named_too() {
        let named = |v: &str| queued_named("%7", v);
        assert_eq!(named("cockpit-review-7-drain-42").as_deref(), Some("cockpit-review-7-drain-42"));
        for v in [
            "cockpit-review-7-drain-",
            "cockpit-review-7-drain-4a",
            "cockpit-review-70-drain-4",
            "cockpit-review-7-drain-4 x",
        ] {
            assert_eq!(named(v), None, "{v}");
        }
    }

    /// #52: the line's first 400 characters land under the pane's key in a private review/.
    #[test]
    fn a_concession_is_written_under_the_key_cut_at_400_characters() {
        let f = fixture("concede-write");
        let state = f.0.display().to_string();
        let long = "é".repeat(MOST + 5);
        assert_eq!(concede(&args(&[&long]), Some(TMUX), Some("%7"), Some(&state), None), Ok(()));
        let dir = f.0.join("tmux-cockpit/review");
        let kept = std::fs::read_to_string(dir.join(format!("concede-{}", key(TMUX, "%7")))).unwrap();
        assert_eq!(kept, "é".repeat(MOST));
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "no temp left: {names:?}");
    }

    /// review-gate's refusals, in its order: no pane, no line, no state folder, and a review/ the
    /// store refuses, each with nothing written.
    #[test]
    fn a_concession_is_refused_with_why_and_nothing_written() {
        let f = fixture("concede-refused");
        let state = f.0.display().to_string();
        let no_pane = Err("not in a tmux pane: TMUX must be set and TMUX_PANE must be %N".to_string());
        assert_eq!(concede(&args(&["why"]), None, Some("%7"), Some(&state), None), no_pane);
        assert_eq!(concede(&args(&["why"]), Some(TMUX), Some("7"), Some(&state), None), no_pane);
        let no_line = Err("it needs a line saying what blocks the goal".to_string());
        assert_eq!(concede(&args(&[]), Some(TMUX), Some("%7"), Some(&state), None), no_line);
        assert_eq!(concede(&args(&[""]), Some(TMUX), Some("%7"), Some(&state), None), no_line);
        let two = Err("it takes one line, as one argument".to_string());
        assert_eq!(concede(&args(&["a", "b"]), Some(TMUX), Some("%7"), Some(&state), None), two);
        let none = Err("no state folder: neither XDG_STATE_HOME nor HOME is an absolute path".to_string());
        assert_eq!(concede(&args(&["why"]), Some(TMUX), Some("%7"), Some("rel"), None), none);
        assert!(!f.0.join("tmux-cockpit").exists(), "nothing made");
        let dir = f.0.join("tmux-cockpit/review");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let open = concede(&args(&["why"]), Some(TMUX), Some("%7"), Some(&state), None);
        let want = crate::store::present_dir(&dir, crate::store::euid()).map(|_| ());
        assert!(want.is_err(), "a folder open to others is refused");
        assert_eq!(open, want);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing written");
    }

    /// A write that fails is said with its path: here a folder stands at the concession's name.
    #[test]
    fn a_write_that_fails_is_said() {
        let f = fixture("concede-fails");
        let state = f.0.display().to_string();
        let dir = f.0.join("tmux-cockpit/review");
        let at = dir.join(format!("concede-{}", key(TMUX, "%7")));
        std::fs::create_dir_all(at.join("x")).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let got = concede(&args(&["why"]), Some(TMUX), Some("%7"), Some(&state), None).unwrap_err();
        assert!(got.starts_with(&format!("cannot write {}: ", crate::store::shown(&at))), "{got}");
    }
}
