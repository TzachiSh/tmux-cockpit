//! review-gate's files in the state folder's `tmux-cockpit/review/` ([`Dir::Review`]): the key a
//! pane's rewake count and concession are named by, and `cockpit-tui concede`, the write behind
//! `review-gate --concede` (#52, #2112). review-gate's Stop reads the concession by its own copy of
//! the key until S4 of #2112 moves that Stop here, and a run.sh row holds the two equal. So it is
//! with the queued review's file ([`queued`]), which review-gate's drain tests by its own copy.
use super::plan::Dir;

/// Whether `spool`, the file `@cockpit_review_spool` names, is a queued review: a regular file and
/// not a link, as review-gate's drain takes it (`[ -f ] && [ ! -L ]`, #2112). The drain keeps its
/// own copy of the test until S4 of #2112 moves the drain here, and a run.sh row holds the two
/// equal. A path that names no such file, as one whose file is gone, is no queued review.
pub fn queued(spool: &str) -> bool {
    std::fs::symlink_metadata(spool).is_ok_and(|m| m.file_type().is_file())
}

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
    let name = format!("concede-{}", key(tmux.unwrap_or_default(), &pane));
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

    /// #2112: a regular file is a queued review, and a missing path, a link to a regular file, a
    /// folder and no path are not, as review-gate's drain takes them.
    #[test]
    fn a_queued_review_is_a_regular_file_and_not_a_link() {
        let f = fixture("queued");
        let (file, link, dir) = (f.0.join("spool.md"), f.0.join("link.md"), f.0.join("dir"));
        std::fs::write(&file, "x").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        std::fs::create_dir(&dir).unwrap();
        let at = |p: &std::path::Path| queued(&p.display().to_string());
        assert!(at(&file));
        assert!(!at(&f.0.join("gone.md")) && !at(&link) && !at(&dir) && !queued(""));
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
