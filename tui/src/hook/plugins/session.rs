//! session (#302, #312, #1624, #2112): the plugin of agent-state's `session` and of Stop's
//! `sub-reconcile`, which keeps the pane's session id, its folder and its transcript as pane
//! options, and at a SessionStart the claude process its hook runs under (#2290). Its grants are
//! the pane's options on SessionStart, UserPromptSubmit, CwdChanged and Stop, which saves the id
//! alone, as review-gate's Stop did (#1624), and `msg/` on SessionStart, where a /clear links the
//! new session's inbox to the old one's (#2676). A SessionStart of resume or clear plans the start
//! note the dispatcher makes once the writes are in ([`crate::msg::start_note`], #2672). It names one
//! pane read,
//! [`session::READ`], and plans its writes from that read with [`session::calls`]. With no pane, as
//! out of a tmux pane, it writes nothing. A read that failed or is of no pane, as of one that is
//! gone, is its fault, so the trace line names it and nothing is written (#2112, S2 plan section
//! 7). No older value stands in for it. A read that tmux cut never gets here: the dispatcher's one
//! read fails on it (#2414).
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plan::{Dir, Op};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::session;

const PANE: &[Cap] = &[Cap::State(Scope::PaneOpts)];
/// A SessionStart's: the pane's options, and `msg/` for a /clear's link (#2676).
const START: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::Files(Dir::Msg))];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SessionStart, matcher: None, caps: START },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: PANE },
    Grant { event: Event::CwdChanged, matcher: None, caps: PANE },
    Grant { event: Event::Stop, matcher: None, caps: PANE },
];

/// The plugin, with no state of its own.
pub struct Session;

impl Plugin for Session {
    fn name(&self) -> &'static str {
        "session"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn reads(&self, _: Event) -> Option<&'static str> {
        Some(session::READ)
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let Some(pane) = cx.pane else {
            return Ok(Effects::default());
        };
        let had = cx.said.and_then(|o| session::had(o, pane)).ok_or(())?;
        let mut seen = session::seen(ev, cx.config);
        // #2290: a SessionStart names the claude its hook runs under, the CLAUDE_PID the verb's
        // one read of its environment took, for the account mod's loaded mark to copy
        if matches!(ev.body, Body::SessionStart(_)) {
            seen.claude = Some(session::claude_of(cx.claude_pid, &crate::data::agents::proc_root()));
        }
        let folder = |d: &str| crate::data::folder_name(d, seen.tp.as_deref());
        let full = !matches!(ev.body, Body::Stop(_));
        let linked = match &ev.body {
            Body::SessionStart(e) if e.source == Some("clear") => link(&seen, &had),
            _ => None,
        };
        // #2672: a resume's note, or a /clear's, on the session the payload names. Claude Code fires
        // resume for --resume, --continue and an interactive /resume, which keeps its process, so a
        // new process is one the hook names and the pane's @cockpit_claude_pid does not. An unread
        // CLAUDE_PID names none, and is never taken for a new one. #2671: a new process in a pane
        // `resume restart` marked was restarted in place by cockpit.
        let note = match &ev.body {
            Body::SessionStart(e) if matches!(e.source, Some("resume" | "clear")) => {
                let new_process = e.source == Some("resume") && matches!(&seen.claude, Some(Some(p)) if *p != had.pid);
                seen.sid.as_deref().and_then(crate::msg::sid_hex).map(|me| crate::msg::Note {
                    me,
                    new_process,
                    by_cockpit: new_process && had.restarted == Some(true),
                })
            }
            _ => None,
        };
        Ok(Effects {
            files: linked.into_iter().collect(),
            tmux: session::calls(pane, &seen, &had, full, &folder),
            note,
            ..Effects::default()
        })
    }
}

/// #2676: a /clear gives the pane a new session id, and cockpit-msg keys an inbox by the id, so the
/// old session's unread mail would drop out of sight. The link `msg/<new hex>.prev` holds the old
/// id, the pane's @cockpit_session before this write, and list and read follow it
/// ([`crate::msg`]). None when the pane held no session id, or the new one.
fn link(seen: &session::Seen, had: &session::Had) -> Option<Op> {
    let new = crate::msg::sid_hex(seen.sid.as_deref()?)?;
    crate::msg::sid_hex(&had.cur).filter(|old| *old != new)?;
    Some(Op::Create {
        dir: Dir::Msg,
        name: format!("{new}.prev"),
        text: format!("{}\n", had.cur),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    /// #2112: a Stop through `sub-reconcile` saves a new id alone, as review-gate's Stop did
    /// (#1624). The old transcript and start folder go, the bump runs, and the payload's folder
    /// and transcript are not written. Nor is @cockpit_dir_before, which the pane lacks.
    #[test]
    fn a_stop_saves_a_new_id_alone_with_no_record() {
        let p = format!(
            r#"{{"session_id":"{ID}","transcript_path":"/t/x.jsonl","cwd":"/","hook_event_name":"Stop","stop_hook_active":false}}"#
        );
        let ev = event::read(Verb::SubReconcile, p.as_bytes()).expect("the payload types");
        let cx = Ctx {
            now: 0,
            us: 0,
            pane: Some("%1"),
            config: None,
            said: Some("%1\u{1f}\u{1f}\u{1f}old\u{1f}/w\u{1f}/w\u{1f}0\u{1f}0\n"),
            tmux_review: None,
            root: None,
            tmux: None,
            rewake_cap: "",
            sets: true,
            faulted: false,
            claude_pid: None,
        };
        let fx = Session.on(&ev, &cx).expect("a whole read");
        let got: Vec<String> = fx.tmux.iter().map(|c| c.join(" ")).collect();
        // #2774: each set twice with -q (session::calls)
        let twice = |c: &str| format!("{c} ; {c}");
        assert_eq!(
            got,
            [
                twice("set-option -pqu -t %1 @cockpit_transcript"),
                twice("set-option -pqu -t %1 @cockpit_resume_dir"),
                twice(&format!("set-option -pq -t %1 @cockpit_session {ID}")),
                "run-shell -C #{@cockpit_layout_bump}".to_string(),
            ]
        );
    }

    /// #2290: a SessionStart names the claude whose `CLAUDE_PID` the verb's one read of its
    /// environment put in [`Ctx::claude_pid`], here this test's own process, named by
    /// [`crate::data::agents::proc_mark`], last, on a pane whose option names another. With none
    /// in it, the option is unset. On a pane whose option names that claude, nothing is written.
    #[test]
    fn a_session_start_names_the_claude_pid_its_ctx_holds() {
        let p = format!(r#"{{"session_id":"{ID}","cwd":"/w","hook_event_name":"SessionStart","source":"compact"}}"#);
        let ev = event::read(Verb::Session, p.as_bytes()).expect("the payload types");
        let me = std::process::id().to_string();
        let mark = crate::data::agents::proc_mark(&crate::data::agents::proc_root(), &me).expect("this test's start time");
        let last = |pid: &str, claude_pid| {
            let said = format!("%1\u{1f}{pid}\u{1f}\u{1f}{ID}\u{1f}/w\u{1f}/w\u{1f}0\u{1f}1\n");
            let cx = Ctx {
                now: 0,
                us: 0,
                pane: Some("%1"),
                config: None,
                said: Some(said.as_str()),
                tmux_review: None,
                root: None,
                tmux: None,
                rewake_cap: "",
                sets: true,
                faulted: false,
                claude_pid,
            };
            let fx = Session.on(&ev, &cx).expect("a whole read");
            fx.tmux.iter().map(|c| c.join(" ")).collect::<Vec<_>>()
        };
        let got = last("1:1", Some(me.as_str()));
        assert_eq!(
            got.last(),
            Some(&format!(
                "set-option -pq -t %1 @cockpit_claude_pid {mark} ; set-option -pq -t %1 @cockpit_claude_pid {mark}"
            )),
            "{got:?}"
        );
        let got = last("1:1", None);
        assert_eq!(
            got.last().map(String::as_str),
            Some("set-option -pqu -t %1 @cockpit_claude_pid ; set-option -pqu -t %1 @cockpit_claude_pid"),
            "{got:?}"
        );
        assert!(last(&mark, Some(me.as_str())).is_empty(), "the same claude");
    }

    /// #2676: the old id of the hook test's pane, which a /clear's SessionStart replaces with ID.
    const OLD: &str = "66666666-7777-4888-9999-aaaaaaaaaaaa";

    /// What the plugin plans for a SessionStart of `source` on a pane whose @cockpit_session is
    /// `cur`, under the hook's root `root`.
    fn started(source: &str, cur: &str, root: &std::path::Path) -> Effects {
        let p = format!(r#"{{"session_id":"{ID}","cwd":"/w","hook_event_name":"SessionStart","source":"{source}"}}"#);
        let ev = event::read(Verb::Session, p.as_bytes()).expect("the payload types");
        let said = format!("%1\u{1f}1:1\u{1f}\u{1f}{cur}\u{1f}/w\u{1f}/w\u{1f}0\u{1f}1\n");
        let cx = Ctx {
            now: 0,
            us: 0,
            pane: Some("%1"),
            config: None,
            said: Some(said.as_str()),
            tmux_review: None,
            root: Some(root),
            tmux: None,
            rewake_cap: "",
            sets: true,
            faulted: false,
            claude_pid: None,
        };
        Session.on(&ev, &cx).expect("a whole read")
    }

    /// #2676: a /clear's SessionStart, on a pane whose @cockpit_session is the old id, links the
    /// new session's inbox to the old one's: msg/<new hex>.prev holds the old id and a newline,
    /// 0600 in a 0700 msg/. It is made once, so a link there already stays, and a link at its name
    /// is not followed.
    #[test]
    fn a_clear_links_the_new_sessions_inbox_to_the_old_ones() {
        use std::os::unix::fs::PermissionsExt;
        let f = crate::hook::apply::tests::fixture("clearlink");
        let root = f.0.join("tmux-cockpit");
        let mode = |p: &std::path::Path| std::fs::symlink_metadata(p).map(|m| m.permissions().mode() & 0o777).ok();
        crate::hook::apply::apply(&root, &started("clear", OLD, &root).files);
        let link = root.join(format!("msg/{}.prev", ID.replace('-', "")));
        assert_eq!(std::fs::read_to_string(&link).ok(), Some(format!("{OLD}\n")));
        assert_eq!((mode(&root.join("msg")), mode(&link)), (Some(0o700), Some(0o600)));
        let other = "77777777-8888-4999-aaaa-bbbbbbbbbbbb";
        crate::hook::apply::apply(&root, &started("clear", other, &root).files);
        assert_eq!(std::fs::read_to_string(&link).ok(), Some(format!("{OLD}\n")), "made once");
        std::fs::remove_file(&link).unwrap();
        std::fs::write(f.0.join("victim"), "keep").unwrap();
        std::os::unix::fs::symlink(f.0.join("victim"), &link).unwrap();
        crate::hook::apply::apply(&root, &started("clear", OLD, &root).files);
        assert_eq!(std::fs::read_to_string(f.0.join("victim")).ok().as_deref(), Some("keep"));
        let names: Vec<_> = std::fs::read_dir(root.join("msg"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temp is left: {names:?}");
    }

    /// #2676: only a /clear links, and only from an old session id the pane holds that is not the
    /// new one: startup, resume, compact and fork plan no link, nor does a clear on a pane with no
    /// session, one that is no session id, or the same id.
    #[test]
    fn no_link_but_a_clears_from_another_session_id() {
        let f = crate::hook::apply::tests::fixture("nolink");
        let root = f.0.join("tmux-cockpit");
        for source in ["startup", "resume", "compact", "fork"] {
            assert!(started(source, OLD, &root).files.is_empty(), "{source}");
        }
        let upper = OLD.to_uppercase();
        for cur in ["", "old", ID, upper.as_str()] {
            assert!(started("clear", cur, &root).files.is_empty(), "{cur:?}");
        }
    }
}
