//! session (#302, #312, #1624, #2112): the plugin of agent-state's `session` and of Stop's
//! `sub-reconcile`, which keeps the pane's session id, its folder and its transcript as pane
//! options, and at a SessionStart the claude process its hook runs under (#2290). Its grants are
//! the pane's options on SessionStart, UserPromptSubmit, CwdChanged and Stop, which saves the id
//! alone, as review-gate's Stop did (#1624). It names one pane read,
//! [`session::READ`], and plans its writes from that read with [`session::calls`]. With no pane, as
//! out of a tmux pane, it writes nothing. A read that failed or is of no pane, as of one that is
//! gone, is its fault, so the trace line names it and nothing is written (#2112, S2 plan section
//! 7). No older value stands in for it. A read that tmux cut never gets here: the dispatcher's one
//! read fails on it (#2414).
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::session;

const PANE: &[Cap] = &[Cap::State(Scope::PaneOpts)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SessionStart, matcher: None, caps: PANE },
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
        Ok(Effects {
            tmux: session::calls(pane, &seen, &had, full, &folder),
            ..Effects::default()
        })
    }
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
            said: Some("%1\u{1f}\u{1f}\u{1f}old\u{1f}/w\u{1f}/w\u{1f}0\n"),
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
            let said = format!("%1\u{1f}{pid}\u{1f}\u{1f}{ID}\u{1f}/w\u{1f}/w\u{1f}1\n");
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
}
