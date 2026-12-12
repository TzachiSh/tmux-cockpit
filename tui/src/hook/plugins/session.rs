//! session (#302, #312, #1624, #2112): the plugin of agent-state's `session` and of Stop's
//! `sub-reconcile`, which keeps the pane's session id, its folder and its transcript as pane
//! options. Its grants are the pane's options on SessionStart, UserPromptSubmit, CwdChanged and
//! Stop, which saves the id alone, as review-gate's Stop did (#1624). It names one pane read,
//! [`session::READ`], and plans its writes from that read with [`session::calls`]. With no pane, as
//! out of a tmux pane, it writes nothing. A read that failed, came back cut or is of no pane, as of
//! one that is gone, is its fault, so the trace line names it and nothing is written (#2112, S2
//! plan section 7). No older value stands in for it.
//!
//! On UserPromptSubmit it also titles a session that has no custom title, from the prompt's first
//! three words ([`mod@title`], #2112), under [`Cap::Context`]. Claude Code sends `session_title`
//! "when the session has a custom title" (<https://code.claude.com/docs/en/hooks>,
//! "UserPromptSubmit input"), and a title a hook sets is one: `sessionTitle` "Sets the session
//! title, with the same effect as `/rename`" ("SessionStart decision control"). So a prompt that
//! carries one gets no title, and a session is titled once. The title needs no pane.
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::{session, title};

const PANE: &[Cap] = &[Cap::State(Scope::PaneOpts)];
const PROMPT: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::Context];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SessionStart, matcher: None, caps: PANE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: PROMPT },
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

    fn reads(&self) -> Option<&'static str> {
        Some(session::READ)
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let title = match &ev.body {
            Body::UserPromptSubmit(e) if e.session_title.is_none() => e.prompt.as_deref().and_then(title::title),
            _ => None,
        };
        let Some(pane) = cx.pane else {
            return Ok(Effects {
                title,
                ..Effects::default()
            });
        };
        let had = cx.said.and_then(|o| session::had(o, pane)).ok_or(())?;
        let seen = session::seen(ev, cx.config);
        let folder = |d: &str| crate::data::folder_name(d, seen.tp.as_deref());
        let full = !matches!(ev.body, Body::Stop(_));
        Ok(Effects {
            tmux: session::calls(pane, &seen, &had, full, &folder),
            title,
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
            pane: Some("%1"),
            config: None,
            said: Some("%1\u{1f}old\u{1f}/w\u{1f}/w\u{1f}0\n"),
        };
        let fx = Session.on(&ev, &cx).expect("a whole read");
        let got: Vec<String> = fx.tmux.iter().map(|c| c.join(" ")).collect();
        assert_eq!(
            got,
            [
                "set-option -pu -t %1 @cockpit_transcript",
                "set-option -pu -t %1 @cockpit_resume_dir",
                format!("set-option -p -t %1 @cockpit_session {ID}").as_str(),
                "run-shell -C #{@cockpit_layout_bump}",
            ]
        );
    }

    /// #2112: a prompt of a session with no custom title gets its first three words as its title,
    /// in a pane and out of one. A prompt that carries `session_title`, a SessionStart, and a
    /// prompt with no word get none.
    #[test]
    fn a_prompt_with_no_custom_title_names_the_session_by_its_first_words() {
        let titled = |p: &str, pane: Option<&str>| {
            let ev = event::read(Verb::Session, p.as_bytes()).expect("the payload types");
            let cx = Ctx {
                now: 0,
                pane,
                config: None,
                said: pane.map(|_| "%1\u{1f}old\u{1f}/w\u{1f}/w\u{1f}0\n"),
            };
            Session.on(&ev, &cx).map(|fx| fx.title)
        };
        let ask = |event: &str, rest: &str| {
            format!(r#"{{"session_id":"{ID}","cwd":"/","hook_event_name":"{event}","prompt":"Fix the board's resume now"{rest}}}"#)
        };
        let want = Ok(Some("fix-the-boards".to_string()));
        assert_eq!(titled(&ask("UserPromptSubmit", ""), None), want);
        assert_eq!(titled(&ask("UserPromptSubmit", ""), Some("%1")), want, "in a pane");
        assert_eq!(titled(&ask("UserPromptSubmit", r#","session_title":"mine""#), None), Ok(None));
        assert_eq!(titled(&ask("SessionStart", ""), None), Ok(None));
        let bare = format!(r#"{{"session_id":"{ID}","hook_event_name":"UserPromptSubmit","prompt":"/clear"}}"#);
        assert_eq!(titled(&bare, None), Ok(None));
    }
}
