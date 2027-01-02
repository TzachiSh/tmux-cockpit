//! The action, text, cmd and state files the panel hands its wrapper, and the
//! state read back at `--resume` ([`HIDE_HEAD`], #278): a panel closed, or left
//! with an action that comes back to it.
use super::app::{Action, App, Aside, Before, InputKind, KINDS, MAX_DRAFT, MODELS, Of, Past, Run, Shown, View, boundary, written};
use super::envelope::{Flow, OutType, Role, Turn};
use super::fill::Fill;
use super::parse::{Opt, Query, Step};
use super::reuse::Reuse;
use super::unfinished::Unfinished;
use crate::board::read_small;
use serde_json::{Map, Value, json};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const HIDE_HEAD: &str = "cockpit-panel-state 12";
/// A panel's state carries the draft, the reply and the conversation: an 8000
/// character draft is 32 KiB at most, so this is far over a real one.
pub const HIDE_MAX: u64 = 1024 * 1024;

/// Control characters out, `\t` and `\n` kept, `\r\n` folded: a stray ESC or
/// C1 byte pasted into a pane is a keystroke, not text. Bidi controls and the
/// line and paragraph separators (U+2028, U+2029) go too (review-510): they
/// reorder or break what the agent reads, and nothing shows them.
pub fn sanitize(s: &str) -> String {
    let kept = |c: char| c == '\t' || c == '\n' || !crate::pick::breaks_line(c);
    s.replace("\r\n", "\n").chars().filter(|&c| kept(c)).collect()
}

/// A terminal's escape sequences out whole, not only their ESC: a CSI
/// (`ESC [` to its final byte), a string (OSC `ESC ]`, DCS `ESC P`, APC `ESC _`,
/// PM `ESC ^`, SOS `ESC X`) to BEL or `ESC \` with its payload (#603; one
/// never terminated ends at the next newline or CR, which stays, #588), and
/// any other `ESC x` pair (review-510's NIT). What is left is text.
pub fn strip_escapes(s: &str) -> String {
    let (mut out, mut it) = (String::new(), s.chars().peekable());
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('[') => while it.next().is_some_and(|x| !('@'..='~').contains(&x)) {},
            Some(']' | 'P' | '_' | '^' | 'X') => {
                while let Some(x) = it.next() {
                    if x == '\u{7}' || (x == '\u{1b}' && it.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                    // never terminated: it ends at the line, which stays (#588)
                    if x == '\n' || x == '\r' {
                        out.push(x);
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The action line, after `<path>.text`, so the wrapper never reads a line whose text is not there
/// yet. Both are created fresh, never followed. `<path>.cmd` is the command the pane ran when it was captured, for the
/// wrapper to check it still runs before the paste lands. A text that has its own pane ([`App::of_text`]) goes with
/// it: `<path>.from` has its claude, then its folder. `stay` asks it to open the panel again on
/// `<path>.back` once the text is in the pane.
pub fn write_action(path: &Path, pane: &str, cmd: &str, of: Option<&Of>, a: &Action, stay: bool) -> std::io::Result<()> {
    fresh(
        Path::new(&format!("{}.cmd", path.display())),
        &format!("{}\n", sanitize(of.map_or(cmd, |o| &o.cmd)).replace('\n', " ")),
    )?;
    if let Some(Of { beside: [dir, claude], .. }) = of {
        fresh(Path::new(&format!("{}.from", path.display())), &format!("{claude}\n{dir}"))?;
    }
    fresh(path, &format!("{} {pane}{}\n", a.verb, if stay { " stay" } else { "" }))
}

/// The action line that has cockpit-panel go to the agent in `pane`, which gets no text.
pub fn write_open(path: &Path, pane: &str) -> std::io::Result<()> {
    fresh(path, &format!("open {pane}\n"))
}

/// The panel's action for cockpit-panel at `f`, the action line last, and beside it what the action does
/// not take along ([`left`]). The text comes before that: there a step is marked, and a panel killed before the
/// action line leaves the text for a tmux buffer. An error leaves none of it, so the panel can go on and try again.
pub fn hand_over(a: &App, f: &Path) -> std::io::Result<()> {
    let Some(act) = &a.action else { return Ok(()) };
    let mut made = vec!["", ".text", ".cmd", ".from", ".basket", ".back", ".mine"];
    // of a send before, whose panel did not come back
    let _ = std::fs::remove_file(f.with_extension("mine"));
    fresh(Path::new(&format!("{}.text", f.display())), &sanitize(&act.text))?;
    let kept = match left(a) {
        Some(h) => Keep::new(a, h, f.into()).write().map(|()| made.extend([".draft", ".words"])),
        None => {
            keep_none();
            Ok(())
        }
    };
    let done = kept.and_then(|()| {
        // each of these is only a way back: the action goes without it
        let said = |what: &str, r: std::io::Result<()>| {
            if let Err(e) = r {
                crate::out::err_line(format_args!("cockpit-tui: {what}: {e}"));
            }
        };
        // before the action line: cockpit-panel clears the basket only when this says
        // the send carried it, and only after the paste lands
        if let Some(b) = &a.sent_basket {
            said("the basket will not be cleared after the send", write_basket(f, b));
        }
        // the kept file as this panel leaves it, when it is its own: the panel that comes back takes only that one
        if let Some(knew) = a.kept_file.as_deref().and_then(super::save::knows) {
            said(
                "the panel that comes back can't take its kept file",
                fresh(&f.with_extension("mine"), &knew),
            );
        }
        // #2875: the view the send came from, for cockpit-panel to reopen on: steps, or a send it refuses
        match hide_body(a, clock()) {
            Some(b) => said("the panel could not come back", write_back(f, &b)),
            None => crate::out::err_line("cockpit-tui: the panel could not come back"),
        }
        write_action(f, &a.pane, &a.cap.cmd, a.of_text(), act, matches!(a.view, View::Steps { .. }))
    });
    match done {
        // from here on a hangup writes none of it again
        Ok(()) => {
            let _ = keep_set(None);
            HOLDS_NONE.store(false, Ordering::SeqCst);
        }
        Err(_) => made.iter().for_each(|x| {
            let _ = std::fs::remove_file(format!("{}{x}", f.display()));
        }),
    }
    done
}

/// `<path>.basket` (#365 child 5): the pane's basket as the send carried it, for
/// the wrapper to clear once the paste lands and only while the option still
/// holds this. Written fresh, never followed, mode 0600, as `.text` is.
pub fn write_basket(path: &Path, body: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.basket", path.display())), body)
}

/// The longest `.expect` or `.yes` written, room for `R` on about 35 claudes at once. The wrapper
/// reads one line of as many bytes: `EXPECT_MAX` in scripts/cockpit-board, to change with this.
pub const EXPECT_MAX: usize = 2048;

/// `.expect`'s text: one line, every ASCII control character out, `\t` and
/// `\n` too, and nothing else, so its bytes are what a shell reader sees.
/// `None` when empty, which would check nothing, or over [`EXPECT_MAX`] bytes,
/// refused rather than cut, as a cut value could never match.
pub fn expect_body(s: &str) -> Option<String> {
    let line: String = s.chars().filter(|c| !c.is_ascii_control()).collect();
    (!line.is_empty() && line.len() <= EXPECT_MAX).then(|| format!("{line}\n"))
}

/// `<path>.expect`, the value the board showed for the target, for the wrapper
/// to check against tmux before it acts. Written before the action line and
/// under `.text`'s rules: created fresh, never followed, mode 0600.
pub fn write_expect(path: &Path, value: &str) -> std::io::Result<()> {
    let b = expect_body(value).ok_or(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "the expected value is empty or too long",
    ))?;
    fresh(Path::new(&format!("{}.expect", path.display())), &b)
}

/// #2671: `<path>.yes`, what the person said yes to on the action's confirm, `words` on one line
/// (#2673, #2902: `text`, `background`, `dropped` and `conversation` for the switch, the first three
/// for the restart, several with a space between; #3043: `sandbox` for the resume), which `cockpit-board` turns into the `--yes` flags of
/// `accounts switch`, `resume restart` or `resume command`. Written before the action line and under `.expect`'s rules.
pub fn write_yes(path: &Path, words: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.yes", path.display())), &format!("{words}\n"))
}

/// #3281: `<path>.next`, the pane id of the agent `cockpit-board` opens the board on after the action. Written
/// before the action line and under `.expect`'s rules.
pub fn write_next(path: &Path, pane: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.next", path.display())), &format!("{pane}\n"))
}

pub(super) fn fresh(p: &Path, body: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(p)?;
    // a file it made but could not fill is removed: nothing half written reads as whole (#2900)
    f.write_all(body.as_bytes()).inspect_err(|_| {
        let _ = std::fs::remove_file(p);
    })
}

/// What a panel holds, and all that a closed one keeps (#3010): [`held`] takes it from the panel,
/// [`Hidden::json`] writes it, [`read_hidden`] reads it back and [`App::unhide_in`] restores it. Whether
/// there is anything to keep, the text for a tmux buffer and the words about it are asked of it alone.
#[derive(Clone)]
pub struct Hidden {
    /// The captured command, kept for the wrapper's pane guard.
    pub cmd: String,
    /// The screen it was left on, as [`screen`] gives it.
    pub view: View,
    pub draft: String,
    pub cur: usize,
    pub out: OutType,
    /// The model picked in More, none when the option's stands.
    pub picked: Option<usize>,
    /// Explore first (#416); [`App::unhide_in`] drops it for a pane that is no longer local.
    pub explore: bool,
    /// The earlier prompts have the text of the run.
    pub kept: bool,
    pub run: Option<Run>,
    pub before: Option<Before>,
    /// The answers to a template, which [`View::Fill`] shows (#2923), or one with no places under its text.
    pub fill: Option<Fill>,
    /// The changes that make a text reusable, which [`View::Reuse`] shows (#3124).
    pub reuse: Option<Reuse>,
    /// The answer a draft was made from (#2979).
    pub compose_back: Option<View>,
    /// The last answer that the panel went on from, which the box leads back to.
    pub past: Option<Past>,
    /// The conversation whose question Esc left open ([`App::asked`]).
    pub asked: Option<Past>,
    /// The form that Esc left ([`App::unfinished`]).
    pub unfinished: Option<Unfinished>,
    /// The words of the one-line boxes that Esc left.
    pub asides: Vec<Aside>,
    /// Those that no box leads to any more and that tmux did not take ([`App::gone`]).
    pub gone: Vec<String>,
    /// The work folder and the repo of the earlier prompt that the text is, and the name of its project when
    /// that is another one than the pane's.
    pub entry: Option<(String, Option<String>, Option<String>)>,
    /// That prompt is what the line in the box looked for.
    pub by_search: bool,
}

/// The screen that a panel left on `v` opens on again: `v`, but for what lies over another screen, and for
/// the lists, which hold nothing and are read again from their folders.
fn screen(v: &View) -> View {
    match under(v) {
        View::Saved | View::Entry { .. } | View::Doing | View::Waiting { .. } => View::Compose,
        // a call that is out or failed has no screen of its own: [`held`] takes the one it went out from
        View::Busy | View::Error { .. } => View::Compose,
        // the file of that name is read again by the next Save
        View::Taken { .. } => View::Name,
        // nothing is typed there
        View::Words { .. } => View::Reuse { sel: 0, scroll: Some(0) },
        View::Input { kind, text, cur, back } => View::Input {
            kind: *kind,
            text: text.clone(),
            cur: *cur,
            back: Box::new(screen(back)),
        },
        v => v.clone(),
    }
}

/// What the panel holds now, on the screen it is on. A call that is out or failed is not in it: its words
/// are in the box that it went out from.
pub fn held(app: &App) -> Hidden {
    let view = match under(&app.view) {
        View::Busy | View::Error { .. } => app.busy_back.as_ref().map_or(View::Compose, screen),
        v => screen(v),
    };
    let (run, before) = app.without_call();
    // the answer a draft was made from, which Esc goes back to
    let compose_back = app.compose_back.clone().filter(|_| view == View::Compose && run.is_some());
    // nothing leads from the box or the list of questions back to any other run
    let home = view == View::Compose || matches!(under_box(&view), View::ExplainAsk { .. });
    let run = run.filter(|_| !home || compose_back.is_some());
    let changes = matches!(view, View::Reuse { .. } | View::Change | View::Name);
    // the changes to a saved template with no places lead back to its text
    let fills = changes || matches!(view, View::Fill | View::Result { .. });
    Hidden {
        cmd: app.cap.cmd.clone(),
        entry: app.entry.clone().filter(|_| !home && run.is_none()),
        by_search: app.by_search,
        draft: app.kept_draft().into(),
        cur: app.cur.min(app.kept_draft().len()),
        out: app.out,
        picked: app.picked,
        explore: app.explore,
        kept: app.kept && run.is_some(),
        before: before.filter(|_| run.is_some()).map(|b| Before {
            view: screen(&b.view),
            run: b.run,
        }),
        // these answers were typed for this pane, whichever one the next panel finds
        fill: app.fill.clone().filter(|_| fills).map(|mut f| {
            f.of.get_or_insert_with(|| app.of());
            f
        }),
        reuse: app.reuse.clone().filter(|_| changes),
        run,
        compose_back,
        past: app.past.clone(),
        asked: app.asked.clone(),
        unfinished: app.unfinished.clone(),
        asides: app.asides.clone(),
        gone: app.gone.clone(),
        view,
    }
}

/// What the panel holds once its text is in the pane. The words that were sent, or that the text was made
/// from, are used. A step is done, and the next one is lit.
pub fn sent(app: &App) -> Hidden {
    let used = under(&app.view) == &View::Compose || app.action.as_ref().is_some_and(|a| a.text == app.draft);
    let mut h = held(app);
    if used || !app.other_words() {
        (h.draft, h.cur) = Default::default();
    }
    if let View::Steps { items, sel, done, .. } = &mut h.view {
        done[*sel] = true;
        let next = (*sel + 1..items.len()).find(|&i| !done[i] && !items[i].cmd.is_empty());
        *sel = next.unwrap_or(*sel);
    }
    h
}

/// What a panel that ends with an action keeps for the next one: the steps that are left, and else only
/// typed words that were not sent. Those left in a one-line box are, with the answer or the text that leads
/// back to it.
pub fn left(app: &App) -> Option<Hidden> {
    let mut h = sent(app);
    if h.led() {
        // behind a draft made from an answer, that answer
        if let Some(answer) = h.compose_back.take() {
            h.view = answer;
        }
    } else if !matches!(h.view, View::Steps { .. }) {
        h = h.words_alone();
    }
    h.kept()
}

/// The panel as text for a file, saved at `now` (unix seconds), or `None` when it is too much to keep or
/// could not be read back.
pub fn hide_body(a: &App, now: u64) -> Option<String> {
    held(a).body(&a.pane, now)
}

impl Hidden {
    /// Words were left in a box that only its conversation leads back to. A question about the screen is
    /// asked from the panel's own box.
    fn led(&self) -> bool {
        self.asides.iter().any(|a| a.kind != InputKind::Explain)
    }

    /// The words in the box and in those that it leads to, and the last answer, which its own may be now.
    fn words_alone(mut self) -> Self {
        let old = Past::renew(&mut self.past, self.run.take(), &mut self.asides);
        self.gone.extend(old.into_iter().map(|a| a.text));
        Self {
            cmd: self.cmd,
            view: View::Compose,
            draft: self.draft,
            cur: self.cur,
            out: self.out,
            picked: self.picked,
            explore: self.explore,
            kept: false,
            run: None,
            before: None,
            fill: None,
            reuse: None,
            compose_back: None,
            past: self.past,
            asked: self.asked,
            unfinished: self.unfinished,
            asides: self.asides,
            gone: self.gone,
            entry: None,
            by_search: false,
        }
    }

    /// It, or `None` when it holds nothing. Steps that are all in the pane are used up.
    fn kept(self) -> Option<Self> {
        let over =
            |items: &[Step], done: &[bool]| done.contains(&true) && items.iter().zip(done).all(|(s, done)| *done || s.cmd.is_empty());
        let h = match &self.view {
            View::Steps { items, done, .. } if !self.led() && over(items, done) => self.words_alone(),
            _ => self,
        };
        (!h.parts().is_empty()).then_some(h)
    }

    /// Each thing it holds that was typed or paid for, by name and as text. None: there is nothing to keep.
    /// Each field and each screen is named, so a new one is asked about here.
    fn parts(&self) -> Vec<(&'static str, String)> {
        let Self {
            view,
            draft,
            run,
            before,
            // under a result or changes its text is there already
            fill,
            reuse,
            // the answer is in the run
            compose_back: _,
            past,
            asked,
            unfinished,
            asides,
            gone,
            // settings and where its text is from, no work
            entry: _,
            by_search: _,
            cmd: _,
            cur: _,
            out: _,
            picked: _,
            explore: _,
            kept: _,
        } = self;
        let (typed, shown) = match view {
            View::Input { text, back, .. } => (text.as_str(), &**back),
            v => ("", v),
        };
        let named = |on: bool, name| if on { name } else { "template" };
        let screen = match shown {
            // these two hold nothing, and the run has the words of the others
            View::Compose | View::ExplainAsk { .. } | View::Question { .. } | View::Answer { .. } => None,
            View::Result { text, .. } => Some(("text", text.clone())),
            View::Steps { .. } => Some(("steps", written(shown))),
            View::Fill => fill.as_ref().map(|f| (named(f.boxes.touched(), "filled template"), f.plain())),
            View::Reuse { .. } | View::Change | View::Name => reuse.as_ref().map(|r| match r.from {
                Some(_) => (named(r.unsaved(), "changed template"), r.plain()),
                None => ("reusable text", r.plain()),
            }),
            // [`screen`] gives none of these
            View::Input { .. }
            | View::Kinds { .. }
            | View::Busy
            | View::Ask { .. }
            | View::Taken { .. }
            | View::Words { .. }
            | View::Delete { .. }
            | View::More { .. }
            | View::Saved
            | View::Entry { .. }
            | View::Doing
            | View::Waiting { .. }
            | View::Basket { .. }
            | View::Error { .. } => None,
        };
        // a change has the text and the words for it in its turn
        let earlier = before.as_ref().filter(|b| !matches!(b.view, View::Input { .. }));
        let talk = run.as_ref().map(|r| ("conversation", conversation(r, shown)));
        let last = past.as_ref().map(|p| ("last answer", conversation(&p.run, &View::Compose)));
        let question = View::Question { sel: 0, scroll: None };
        let open = asked.as_ref().map(|p| ("Claude's question", conversation(&p.run, &question)));
        let led = past.iter().chain(asked).flat_map(|p| &p.asides);
        let left = asides.iter().chain(led).map(|a| &a.text).chain(gone).map(String::as_str);
        let lines = [typed].into_iter().chain(left);
        let lines: Vec<_> = lines.filter(|t| !t.trim().is_empty()).collect();
        let name = if lines.len() > 1 { "typed lines" } else { "typed line" };
        let all = [
            Some((name, lines.join("\n\n"))),
            Some(("words", draft.clone())),
            screen,
            earlier.map(|b| ("earlier text", written(&b.view))),
            talk,
            last,
            open,
            unfinished.as_ref().map(|f| (f.name(), f.plain())),
        ];
        all.into_iter().flatten().filter(|(_, text)| !text.trim().is_empty()).collect()
    }

    /// All of it as text, a blank line between.
    pub fn text(&self) -> String {
        let all: Vec<_> = self.parts().into_iter().map(|p| p.1).collect();
        // it may be pasted from a tmux buffer, where a control character is a key
        sanitize(&strip_escapes(&all.join("\n\n")))
    }

    /// It holds work for the pane that the panel is for. An answer, a question left open and the answers to a template have
    /// their own with them ([`Run::of`], [`Fill::of`]), on the screen or left.
    fn for_pane(&self) -> bool {
        let mut own = Self {
            past: None,
            asked: None,
            unfinished: None,
            ..self.clone()
        };
        match under_box(&self.view) {
            View::Answer { .. } => {
                (own.view, own.run) = (View::Compose, None);
                // the others are left in the boxes of that answer
                own.asides.retain(|a| a.kind == InputKind::Explain);
            }
            View::Fill => (own.view, own.fill) = (View::Compose, None),
            _ => {}
        }
        !own.parts().is_empty()
    }

    /// The names of what it holds, empty when that is nothing.
    pub fn names(&self) -> String {
        let names: Vec<_> = self.parts().into_iter().map(|p| p.0).collect();
        match &names[..] {
            [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
            _ => names.concat(),
        }
    }

    /// The file's text. It is read back as the next panel will read it, so one that would be refused is
    /// never written, and its text goes to a tmux buffer.
    pub fn body(&self, pane: &str, now: u64) -> Option<String> {
        let written = || {
            let b = format!("{HIDE_HEAD}\n{}\n", self.json(pane, now).ok_or("a screen with no form")?);
            if b.len() as u64 > HIDE_MAX {
                return Err("too much to keep".into());
            }
            read_body(&b, pane, now).map(|_| b)
        };
        let why = |e: &String| {
            crate::out::err_line(format_args!("cockpit-tui: the panel's state is not kept, only its text: {e}"));
        };
        written().inspect_err(why).ok()
    }

    fn json(&self, pane: &str, now: u64) -> Option<Value> {
        let Hidden {
            cmd,
            view,
            draft,
            cur,
            out,
            picked,
            explore,
            kept,
            run,
            before,
            fill,
            reuse,
            compose_back,
            past,
            asked,
            unfinished,
            asides,
            gone,
            entry,
            by_search,
        } = self;
        let mut j = json!({
            "pane": pane,
            "saved": now,
            "cmd": cmd,
            "draft": draft,
            "cur": cur,
            "out": out.as_str(),
            "picked": picked,
            "explore": explore,
            "kept": kept,
            "view": view_out(view)?,
            "run": run.as_ref().map(run_out),
            "entry": entry,
            "asides": asides_out(asides),
        });
        if !gone.is_empty() {
            j["gone"] = json!(gone);
        }
        if *by_search && entry.is_some() {
            j["by_search"] = json!(true);
        }
        if let Some(b) = before {
            j["before"] = json!([view_out(&b.view)?, run_out(&b.run)]);
        }
        for (key, p) in [("past", past), ("asked", asked)] {
            if let Some(p) = p {
                j[key] = json!([run_out(&p.run), asides_out(&p.asides)]);
            }
        }
        if let Some(f) = unfinished {
            j["unfinished"] = f.state(|v| view_out(&screen(v)))?;
        }
        if let Some(b) = compose_back {
            j["compose_back"] = view_out(b)?;
        }
        if let Some(r) = reuse {
            j["reuse"] = r.state(view_out(&screen(&r.back))?)?;
        }
        if let Some(f) = fill {
            j["fill"] = f.state();
        }
        Some(j)
    }
}

/// #2875: `<path>.back`, the [`hide_body`] of the view a send came from, created fresh, never
/// followed, mode 0600, for cockpit-panel to reopen the panel on: on the next step, or on the same text
/// when it refuses the send. It lives in the wrapper's private folder.
pub fn write_back(path: &Path, body: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.back", path.display())), body)
}

/// The view a box or a list lies over: where the person goes back to. A question
/// lies over the view they came from, as More does, the lists of the basket and of the kinds over the draft.
pub fn under(v: &View) -> &View {
    match v {
        View::Ask { back, .. } | View::More { back, .. } | View::Delete { back, .. } => under(back),
        View::Basket { .. } | View::Kinds { .. } => &View::Compose,
        v => v,
    }
}

/// What a one-line box lies over; any other view is its own.
pub fn under_box(v: &View) -> &View {
    match v {
        View::Input { back, .. } => under(back),
        v => v,
    }
}

/// The conversation to read, for a tmux buffer: cleaned as any text a pane gets, since a control
/// character in it would act as a key when it is pasted. A write keeps no log, so its turns
/// are read: a change, the questions and the answers. `v` is the view it is shown on.
fn conversation(r: &Run, v: &View) -> String {
    let mut log = r.log.clone();
    if !r.flow.is_qa() {
        log.extend(r.turns.iter().map(|t| (t.role == Role::User, t.text.clone())));
    } else if matches!(v, View::Question { .. }) {
        log.push((false, r.question.clone()));
    }
    let said = |(you, t): &(bool, String)| format!("{}:\n{t}", if *you { "You" } else { "Claude" });
    let ready = r.ready.iter().map(|t| format!("The prompt for the agent:\n{t}"));
    log.iter().map(said).chain(ready).collect::<Vec<_>>().join("\n\n")
}

/// What a panel that ends keeps beside the action file `path`: set by the loop before each
/// frame and by the exit with no action, written once by [`keep_once`].
pub struct Keep {
    pub path: std::path::PathBuf,
    pane: String,
    /// For the pane's slot, none when another panel holds the slot.
    held: Option<Hidden>,
    /// It as text, which the wrapper puts in a tmux buffer when the slot refuses.
    pub text: String,
    /// `<action>.words`, for cockpit-panel's status line: what is kept. A call that is out ends with the panel, and the line says so.
    pub words: String,
    /// The work is for the pane that the panel was opened on, so its folder and claude are kept too
    /// ([`Hidden::for_pane`]).
    pub own: bool,
    /// The pane's kept file, which this panel writes, with the folder and the claude that it was opened on
    /// ([`App::kept_file`]).
    kept: Option<std::path::PathBuf>,
    beside: [String; 2],
}

impl Keep {
    /// All that the panel holds, or `None` when that is nothing (#2900).
    pub fn of(app: &App, path: std::path::PathBuf) -> Option<Self> {
        held(app).kept().map(|h| Self::new(app, h, path))
    }

    fn new(app: &App, h: Hidden, path: std::path::PathBuf) -> Self {
        let call = if app.view == View::Busy {
            ", the call that was out dropped"
        } else {
            ""
        };
        Self {
            path,
            pane: app.pane.clone(),
            text: h.text(),
            words: format!("{} kept{call}\n", h.names()),
            own: h.for_pane(),
            kept: app.kept_file.clone().filter(|_| !app.hide_taken),
            beside: app.beside.clone(),
            held: (!app.hide_taken).then_some(h),
        }
    }

    /// The state for the pane's slot, stamped `now`.
    pub fn body(&self, now: u64) -> Option<String> {
        self.held.as_ref()?.body(&self.pane, now)
    }

    /// The pane's kept file as it would be written at `now`, none when the panel can't keep its state: another
    /// panel holds the file, or it is too much.
    pub fn file(&self, now: u64) -> Option<String> {
        let [folder, claude] = if self.own { self.beside.clone() } else { Default::default() };
        let claude = if self.own { format!("pane:{claude}") } else { claude };
        super::save::text(&self.body(now)?, &claude, &folder, &self.text)
    }

    /// The pane's kept file ([`super::save::put`]), and `<action>.words` for cockpit-panel's note. When the state
    /// can't be kept, `<action>.draft` with the text, which cockpit-panel puts in a tmux buffer: that failing is
    /// the error.
    fn write(self) -> std::io::Result<()> {
        if let (Some(to), Some(file)) = (&self.kept, self.file(clock()))
            && super::save::put(to, Some(&file)).is_ok()
        {
            // without it only the note is missing
            let _ = fresh(Path::new(&format!("{}.words", self.path.display())), &self.words);
            return Ok(());
        }
        // No kept file for this panel, one that is not its own, or more than a file keeps. The text goes beside
        // the action first, and only then an older copy of this work in the panel's own file
        write_text(&self.path, &self.text)?;
        if let Some(to) = &self.kept {
            let _ = super::save::put(to, None);
        }
        Ok(())
    }
}

/// The time now, in seconds.
pub(super) fn clock() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

static KEEP: std::sync::Mutex<Option<Keep>> = std::sync::Mutex::new(None);
static KEEPING: AtomicBool = AtomicBool::new(false);
static KEPT: AtomicBool = AtomicBool::new(false);
/// The panel's loop said last that the panel holds nothing ([`keep_set`] with none). Before its first word, and
/// after an action went to cockpit-panel with what was left, nobody said so, and a hangup removes nothing.
static HOLDS_NONE: AtomicBool = AtomicBool::new(false);

/// The panel holds nothing to keep at a way out: the kept file of before says more than that, and goes.
pub fn keep_none() {
    let Some(to) = TO.lock().ok().and_then(|to| to.clone()) else {
        return;
    };
    if let Err(e) = super::save::put(&to, None) {
        crate::out::err_line(format_args!("cockpit-tui: the pane's kept file is not the panel's, it stays: {e}"));
    }
}

/// The pane's kept file, for a way out that holds nothing to keep ([`keep_none`]).
static TO: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// Names the pane's kept file `to` for [`keep_none`], once, before the panel's first frame.
pub fn keep_at(to: Option<std::path::PathBuf>) {
    if let Ok(mut at) = TO.lock() {
        *at = to;
    }
}

/// #2900: what a hangup or an exit with no action would keep now; `None` keeps nothing.
/// False when a hangup has begun to write already, so `k` may never be written.
pub fn keep_set(k: Option<Keep>) -> bool {
    if let Ok(mut g) = KEEP.lock() {
        HOLDS_NONE.store(k.is_none(), Ordering::SeqCst);
        *g = k;
    }
    !KEEPING.load(Ordering::SeqCst)
}

/// `<path>.draft`: what the panel holds, as text, beside a state that brings it back.
pub fn write_text(path: &Path, text: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.draft", path.display())), text)
}

/// #2900: writes what [`keep_set`] holds, once. The exit
/// with no action and the terminal's hangup watch both call it; the second waits until the first is done, so
/// the process never ends in the middle of the write, then returns `None`, as does a call with nothing to keep.
/// A write flushes to the disk, and a flush can't be given up: on a disk that never answers both wait, until the
/// disk answers or the process is killed.
pub fn keep_once() -> Option<std::io::Result<()>> {
    if KEEPING.swap(true, Ordering::SeqCst) {
        while !KEPT.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        return None;
    }
    let k = KEEP.lock().ok().and_then(|mut g| g.take());
    if k.is_none() && HOLDS_NONE.load(Ordering::SeqCst) {
        keep_none();
    }
    let r = k.map(Keep::write);
    KEPT.store(true, Ordering::SeqCst);
    r
}

fn kind_out(k: InputKind) -> &'static str {
    match k {
        InputKind::Other => "other",
        InputKind::Explain => "explain",
        InputKind::FollowUp => "followup",
        InputKind::Change => "change",
    }
}

fn kind_in(s: &str) -> Result<InputKind, String> {
    let all = [InputKind::Other, InputKind::Explain, InputKind::FollowUp, InputKind::Change];
    all.into_iter().find(|k| kind_out(*k) == s).ok_or("an unknown box".into())
}

fn view_out(v: &View) -> Option<Value> {
    Some(match v {
        // [`screen`] gives none of these
        View::Busy
        | View::Error { .. }
        | View::More { .. }
        | View::Delete { .. }
        | View::Ask { .. }
        | View::Basket { .. }
        | View::Kinds { .. }
        | View::Taken { .. }
        | View::Words { .. }
        | View::Saved
        | View::Entry { .. }
        | View::Doing
        | View::Waiting { .. } => {
            return None;
        }
        View::Fill => json!({"v": "fill"}),
        View::Reuse { sel, .. } => json!({"v": "reuse", "sel": sel}),
        View::Change => json!({"v": "change"}),
        View::Name => json!({"v": "name"}),
        View::Compose => json!({"v": "compose"}),
        View::Question { sel, .. } => json!({"v": "question", "sel": sel}),
        View::Input { kind, text, cur, back } => {
            json!({"v": "input", "kind": kind_out(*kind), "text": text, "cur": cur, "back": view_out(back)?})
        }
        View::Result { label, text, scroll } => json!({"v": "result", "label": label, "text": text, "scroll": scroll}),
        View::Steps { label, items, sel, done } => {
            let steps: Vec<Value> = items
                .iter()
                .zip(done)
                .map(|(s, d)| json!({"lang": s.lang, "note": s.note, "cmd": s.cmd, "done": d}))
                .collect();
            json!({"v": "steps", "label": label, "sel": sel, "steps": steps})
        }
        View::ExplainAsk { sel } => json!({"v": "explainask", "sel": sel}),
        View::Answer { scroll, .. } => json!({"v": "answer", "scroll": scroll}),
    })
}

fn turns_out(ts: &[Turn]) -> Value {
    let role = |r: Role| if r == Role::User { "user" } else { "assistant" };
    ts.iter().map(|t| json!([role(t.role), t.text])).collect()
}

fn opts_out(os: &[Opt]) -> Value {
    os.iter().map(|o| json!([o.label, o.recommended])).collect()
}

fn ask_out(a: &super::ask::AskCode) -> String {
    json!({
        "at": a.at,
        "path": a.path,
        "repo": a.repo.to_string_lossy(),
        "code": a.code,
        "hidden": a.hidden,
        "cut": a.cut,
        "asked": [a.asked.0, a.asked.1],
        "shown": [a.shown.0, a.shown.1],
    })
    .to_string()
}

fn ask_in(s: &str) -> Result<super::ask::AskCode, String> {
    let v: Value = serde_json::from_str(s).map_err(|_| "a bad ask".to_string())?;
    let mut o = Obj::of(v)?;
    let pair = |v: Value| -> Result<(u32, u32), String> {
        let [a, b] = tuple(v)?;
        let n = |x: Value| x.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("a bad line");
        Ok((n(a)?, n(b)?))
    };
    let a = super::ask::AskCode {
        at: o.text("at")?,
        path: o.text("path")?,
        repo: o.text("repo")?.into(),
        code: o.text("code")?,
        hidden: o
            .take("hidden")?
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("a bad count")?,
        cut: o.take("cut")?.as_bool().ok_or("a bad cut")?,
        asked: pair(o.take("asked")?)?,
        shown: pair(o.take("shown")?)?,
    };
    o.done()?;
    // ask::load_in refuses such a path, its repo's folders included, so a state file that holds
    // one is forged (#936), or a build from before #1850 wrote it, whose load_in took U+2028 and
    // U+2029: such a state is refused as its ask would be (#1886).
    let repo = a.repo.to_string_lossy();
    if crate::pick::clean(&a.path) != a.path || crate::pick::clean(&repo) != repo {
        return Err("the ask's path or repo has a control, bidi or separator character".into());
    }
    Ok(a)
}

fn asides_out(asides: &[Aside]) -> Value {
    asides.iter().map(|a| json!([kind_out(a.kind), a.about, a.text])).collect()
}

fn asides_in(all: Vec<Value>) -> Result<Vec<Aside>, String> {
    let one = |a| {
        let [kind, about, words] = tuple(a)?;
        Ok(Aside {
            kind: kind_in(&text(kind)?)?,
            about: text(about)?,
            text: text(words)?,
        })
    };
    all.into_iter().map(one).collect()
}

fn run_out(r: &Run) -> Value {
    let (flow, draft, out) = match &r.flow {
        Flow::Write { draft, out } => ("write", Some(draft.clone()), Some(out.as_str())),
        Flow::Fix { draft } => ("fix", Some(draft.clone()), None),
        Flow::Explain => ("explain", None, None),
        // an ask's code and ref ride in `draft`, one JSON string (#365)
        Flow::Ask(a) => ("ask", Some(ask_out(a)), None),
    };
    let qstack: Vec<Value> = r
        .qstack
        .iter()
        .map(|s| json!([s.text, opts_out(&s.options), turns_out(&s.turns), s.at]))
        .collect();
    let ahead: Vec<Value> = r.ahead.iter().map(|q| json!([q.text, opts_out(&q.options)])).collect();
    let log: Vec<Value> = r.log.iter().map(|(you, t)| json!([you, t])).collect();
    let mut j = json!({
        "flow": flow,
        "draft": draft,
        "out": out,
        "turns": turns_out(&r.turns),
        "rounds": r.rounds,
        "max": r.max,
        "qstack": qstack,
        "ahead": ahead,
        "question": r.question,
        "options": opts_out(&r.options),
        "log": log,
        "ready": r.ready,
        "model": r.model,
        "pending_turn": r.pending_turn,
        "guessed_from": r.guessed_from,
    });
    of_out(&mut j, r.of.as_ref());
    j
}

/// The pane that a text is for, beside it in `j`. [`of_in`] reads it.
pub(super) fn of_out(j: &mut Value, of: Option<&Of>) {
    if let Some(Of {
        cmd,
        beside: [dir, claude],
    }) = of
    {
        j["of"] = json!([cmd, dir, claude]);
    }
}

pub(super) fn of_in(o: &mut Obj) -> Result<Option<Of>, String> {
    let Some(v) = o.0.remove("of") else { return Ok(None) };
    let [cmd, dir, claude] = tuple(v)?;
    Ok(Some(Of {
        cmd: text(cmd)?,
        beside: [text(dir)?, text(claude)?],
    }))
}

/// One JSON object read strictly: each key taken once, a missing one or one
/// left over refused, so a file this version did not write is never half read.
pub(super) struct Obj(Map<String, Value>);

impl Obj {
    pub(super) fn of(v: Value) -> Result<Obj, String> {
        match v {
            Value::Object(m) => Ok(Obj(m)),
            _ => Err("an object expected".into()),
        }
    }
    pub(super) fn take(&mut self, k: &str) -> Result<Value, String> {
        self.0.remove(k).ok_or(format!("no {k}"))
    }
    /// `k` when it is there.
    pub(super) fn may(&mut self, k: &str) -> Option<Value> {
        self.0.remove(k)
    }
    pub(super) fn text(&mut self, k: &str) -> Result<String, String> {
        text(self.take(k)?).map_err(|e| format!("{k}: {e}"))
    }
    fn opt_text(&mut self, k: &str) -> Result<Option<String>, String> {
        match self.take(k)? {
            Value::Null => Ok(None),
            v => text(v).map(Some).map_err(|e| format!("{k}: {e}")),
        }
    }
    pub(super) fn num(&mut self, k: &str) -> Result<usize, String> {
        num(self.take(k)?).map_err(|e| format!("{k}: {e}"))
    }
    fn opt_num(&mut self, k: &str) -> Result<Option<usize>, String> {
        match self.take(k)? {
            Value::Null => Ok(None),
            v => num(v).map(Some).map_err(|e| format!("{k}: {e}")),
        }
    }
    pub(super) fn flag(&mut self, k: &str) -> Result<bool, String> {
        self.take(k)?.as_bool().ok_or(format!("{k}: not true or false"))
    }
    pub(super) fn list(&mut self, k: &str) -> Result<Vec<Value>, String> {
        list(self.take(k)?).map_err(|e| format!("{k}: {e}"))
    }
    pub(super) fn done(self) -> Result<(), String> {
        match self.0.keys().next() {
            Some(k) => Err(format!("an unknown key {k}")),
            None => Ok(()),
        }
    }
}

pub(super) fn text(v: Value) -> Result<String, String> {
    match v {
        Value::String(s) => Ok(s),
        _ => Err("not text".into()),
    }
}

pub(super) fn num(v: Value) -> Result<usize, String> {
    v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or("not a count".into())
}

pub(super) fn list(v: Value) -> Result<Vec<Value>, String> {
    match v {
        Value::Array(a) => Ok(a),
        _ => Err("not a list".into()),
    }
}

/// A `[a, b]` or `[a, b, c]` list, exactly `N` long.
pub(super) fn tuple<const N: usize>(v: Value) -> Result<[Value; N], String> {
    list(v)?.try_into().map_err(|_| format!("a list of {N} expected"))
}

/// The cursor `cur` of a box that holds at most MAX_DRAFT characters. One that is off the text is
/// moved onto it, as what was typed is worth more than its place.
pub(super) fn boxed(text: &str, cur: usize) -> Result<usize, String> {
    if text.chars().count() > MAX_DRAFT {
        return Err("a box over its cap".into());
    }
    Ok(boundary(text, cur))
}

fn out_in(s: &str) -> Result<OutType, String> {
    KINDS
        .into_iter()
        .map(|k| k.out)
        .find(|o| o.as_str() == s)
        .ok_or(format!("an unknown type {s}"))
}

fn turns_in(v: Value) -> Result<Vec<Turn>, String> {
    list(v)?
        .into_iter()
        .map(|t| {
            let [r, t] = tuple(t)?;
            let role = match text(r)?.as_str() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                _ => return Err("an unknown role".into()),
            };
            Ok(Turn { role, text: text(t)? })
        })
        .collect()
}

fn opts_in(v: Value) -> Result<Vec<Opt>, String> {
    list(v)?
        .into_iter()
        .map(|o| {
            let [l, r] = tuple(o)?;
            let recommended = r.as_bool().ok_or("a bad recommended mark")?;
            Ok(Opt {
                label: text(l)?,
                recommended,
            })
        })
        .collect()
}

fn view_in(v: Value, nested: bool) -> Result<View, String> {
    let mut o = Obj::of(v)?;
    let v = match o.text("v")?.as_str() {
        "compose" => View::Compose,
        "fill" => View::Fill,
        "change" => View::Change,
        "name" => View::Name,
        "reuse" => View::Reuse {
            sel: o.num("sel")?,
            scroll: Some(0),
        },
        "question" => View::Question {
            sel: o.num("sel")?,
            scroll: None,
        },
        // a box opens from a question, the asks or an answer: never from a box
        "input" if !nested => {
            let kind = kind_in(&o.text("kind")?)?;
            let text = o.text("text")?;
            let cur = boxed(&text, o.num("cur")?)?;
            let back = Box::new(view_in(o.take("back")?, true)?);
            if kind == InputKind::Change && !matches!(*back, View::Result { .. } | View::Steps { .. }) {
                return Err("a change with no text to change".into());
            }
            View::Input { kind, text, cur, back }
        }
        "result" => View::Result {
            label: o.text("label")?,
            text: o.text("text")?,
            scroll: o.num("scroll")?,
        },
        "steps" => {
            let (label, sel) = (o.text("label")?, o.num("sel")?);
            let (mut items, mut done) = (vec![], vec![]);
            for s in o.list("steps")? {
                let mut s = Obj::of(s)?;
                done.push(s.flag("done")?);
                items.push(Step {
                    lang: s.text("lang")?,
                    note: s.text("note")?,
                    cmd: s.text("cmd")?,
                });
                s.done()?;
            }
            if sel >= items.len() {
                return Err("no step to come back to".into());
            }
            View::Steps { label, items, sel, done }
        }
        "explainask" => View::ExplainAsk { sel: o.num("sel")? },
        "answer" => View::Answer { scroll: o.num("scroll")? },
        x => return Err(format!("an unknown view {x}")),
    };
    o.done()?;
    Ok(v)
}

fn run_in(v: Value) -> Result<Run, String> {
    let mut o = Obj::of(v)?;
    let flow = match (o.text("flow")?.as_str(), o.opt_text("draft")?, o.opt_text("out")?) {
        ("write", Some(draft), Some(out)) => Flow::Write { draft, out: out_in(&out)? },
        ("fix", Some(draft), None) => Flow::Fix { draft },
        ("explain", None, None) => Flow::Explain,
        ("ask", Some(a), None) => Flow::Ask(ask_in(&a)?),
        _ => return Err("a bad flow".into()),
    };
    let turns = turns_in(o.take("turns")?)?;
    let (rounds, max) = (o.num("rounds")?, o.num("max")?);
    let mut qstack: Vec<Shown> = vec![];
    for q in o.list("qstack")? {
        let [q, opts, ts, at] = tuple(q)?;
        let at = num(at)?;
        // a batch's later question follows the one before it
        if at > 0 && qstack.last().is_none_or(|s| s.at + 1 != at) {
            return Err("a question out of its batch".into());
        }
        let (text, options, turns) = (text(q)?, opts_in(opts)?, turns_in(ts)?);
        qstack.push(Shown { text, options, turns, at });
    }
    let mut ahead = vec![];
    for q in o.list("ahead")? {
        let [q, opts] = tuple(q)?;
        ahead.push(Query {
            text: text(q)?,
            options: opts_in(opts)?,
        });
    }
    if !ahead.is_empty() && qstack.is_empty() {
        return Err("questions to come with none on screen".into());
    }
    let question = o.text("question")?;
    let options = opts_in(o.take("options")?)?;
    let mut log = vec![];
    for l in o.list("log")? {
        let [you, t] = tuple(l)?;
        log.push((you.as_bool().ok_or("a bad log mark")?, text(t)?));
    }
    let r = Run {
        of: of_in(&mut o)?,
        flow,
        turns,
        rounds,
        max,
        qstack,
        ahead,
        question,
        options,
        log,
        ready: o.opt_text("ready")?,
        read: None,
        model: o.text("model")?,
        pending_turn: o.flag("pending_turn")?,
        guessed_from: o.opt_num("guessed_from")?,
    };
    o.done()?;
    if r.rounds > r.max {
        return Err("more rounds than the run allows".into());
    }
    Ok(r)
}

/// A [`hide_body`] file read back at `now`, refused unless it is a small regular
/// file that begins with [`HIDE_HEAD`], for this very pane, every key in
/// it known and every value in range.
pub fn read_hidden(path: &Path, pane: &str, now: u64) -> Result<Hidden, String> {
    read_body(&read_small(path, HIDE_MAX)?, pane, now)
}

/// A pane's kept file (#3332), as [`Keep::file`] writes it: the state as [`read_hidden`] takes it, a line with
/// "pane:" and the claude, the folder up to a NUL, and the text of what it holds. Gives the state, the folder, none
/// when that line is empty, and the text, which is there also when the state is refused.
pub fn read_kept(path: &Path, pane: &str, now: u64) -> (Result<Hidden, String>, Option<String>, String) {
    let no = |e: String| (Err(e), None, String::new());
    let all = match read_small(path, HIDE_MAX) {
        Ok(all) => all,
        Err(e) => return no(e),
    };
    let parts: Vec<_> = all.splitn(4, '\n').collect();
    let [head, state, own, rest] = parts[..] else {
        return no("cut short".into());
    };
    let Some((folder, text)) = rest.split_once('\0') else {
        return no("cut short".into());
    };
    let read = read_body(&format!("{head}\n{state}\n"), pane, now);
    (read, (!own.is_empty()).then(|| folder.into()), text.into())
}

fn read_body(body: &str, pane: &str, now: u64) -> Result<Hidden, String> {
    let Some(body) = body.strip_suffix('\n') else {
        return Err("cut short".into());
    };
    let Some((HIDE_HEAD, j)) = body.split_once('\n') else {
        let version = HIDE_HEAD.trim_start_matches(|c: char| !c.is_ascii_digit());
        return Err(format!("not a version {version} state file"));
    };
    if j.contains('\n') {
        return Err("more than one body line".into());
    }
    let mut o = Obj::of(serde_json::from_str(j).map_err(|e| format!("not JSON: {e}"))?)?;
    if o.text("pane")? != pane {
        // a pane by its id tells a person nothing (#1407)
        return Err("it is for another pane".into());
    }
    let saved = o.num("saved")? as u64;
    // a minute of slack for a clock set back
    if saved > now.saturating_add(60) {
        return Err("it is dated in the future".into());
    }
    let (cmd, draft) = (o.text("cmd")?, o.text("draft")?);
    let cur = boxed(&draft, o.num("cur")?)?;
    let out = out_in(&o.text("out")?)?;
    let picked = o.opt_num("picked")?;
    if picked.is_some_and(|m| m >= MODELS.len()) {
        return Err("an unknown model".into());
    }
    let explore = o.flag("explore")?;
    let kept = o.flag("kept")?;
    let view = view_in(o.take("view")?, false)?;
    let run = match o.take("run")? {
        Value::Null => None,
        v => Some(run_in(v)?),
    };
    let before = match o.0.remove("before") {
        None => None,
        Some(v) => {
            let [view, r] = tuple(v)?;
            let (view, r) = (view_in(view, false)?, run_in(r)?);
            // a round is a write's, on its text, and goes on from the questions it had
            let text = matches!(under_box(&view), View::Result { .. } | View::Steps { .. });
            let writes = |r: &Run| matches!(r.flow, Flow::Write { .. });
            if !text || !writes(&r) || !run.as_ref().is_some_and(writes) {
                return Err("a round on no written text".into());
            }
            Some(Before { view, run: r })
        }
    };
    let compose_back = match o.0.remove("compose_back") {
        None => None,
        Some(v) => match (view_in(v, true)?, &view, &run) {
            (b @ View::Answer { .. }, View::Compose, Some(_)) => Some(b),
            _ => return Err("a draft made from no answer".into()),
        },
    };
    let entry = match o.take("entry")? {
        Value::Null => None,
        _ if run.is_some() || view == View::Compose => return Err("an earlier prompt on another view".into()),
        v => {
            let [dir, repo, from] = tuple(v)?;
            let some = |v: Value| Some(v).filter(|v| !v.is_null()).map(text).transpose();
            Some((text(dir)?, some(repo)?, some(from)?))
        }
    };
    let by_search = o.may("by_search").is_some();
    let asides = asides_in(o.list("asides")?)?;
    // only its conversation leads back to such a box
    if run.is_none() && asides.iter().any(|a| a.kind != InputKind::Explain) {
        return Err("words for a conversation that is not there".into());
    }
    let mut past_in = |key| -> Result<Option<Past>, String> {
        let Some(v) = o.0.remove(key) else { return Ok(None) };
        let [run, asides] = tuple(v)?;
        Ok(Some(Past {
            run: run_in(run)?,
            asides: asides_in(list(asides)?)?,
        }))
    };
    let (past, asked) = (past_in("past")?, past_in("asked")?);
    if past.as_ref().is_some_and(|p| !p.run.flow.is_qa() || !p.run.answered()) {
        return Err("a last answer with none".into());
    }
    if asked.as_ref().is_some_and(|p| p.run.qstack.is_empty()) {
        return Err("an open question with none".into());
    }
    let unfinished = match o.0.remove("unfinished") {
        None => None,
        Some(v) => Some(Unfinished::restore(v, |v| view_in(v, true)).map_err(|e| format!("its unfinished form: {e}"))?),
    };
    let gone = match o.0.remove("gone") {
        None => vec![],
        Some(v) => list(v)?.into_iter().map(text).collect::<Result<_, _>>()?,
    };
    let reuse = match (&view, o.0.remove("reuse")) {
        (View::Reuse { .. } | View::Change | View::Name, Some(v)) => {
            let r = Reuse::restore(v, |v| view_in(v, true)).map_err(|e| format!("its changes: {e}"))?;
            let n = r.plan().map_or(0, |p| (p.edits.len() + p.left.len()).max(1));
            if matches!(&view, View::Reuse { sel, .. } if *sel >= n) {
                return Err("a change that is not there".into());
            }
            if (view == View::Change) != r.one.is_some() {
                return Err("one change on a screen of its own, or none".into());
            }
            Some(r)
        }
        (View::Reuse { .. } | View::Change | View::Name, None) => return Err("a view of changes, with none".into()),
        (_, None) => None,
        _ => return Err("changes under another view".into()),
    };
    let fill = match o.0.remove("fill") {
        None if view == View::Fill => return Err("a template to fill in, with no answers".into()),
        None => None,
        Some(v) if (matches!(view, View::Fill | View::Result { .. }) || reuse.is_some()) && run.is_none() => {
            let f = Fill::restore(v).map_err(|e| format!("its answers: {e}"))?;
            if f.fixed().is_some() == (view == View::Fill) {
                return Err("answers under another view".into());
            }
            Some(f)
        }
        Some(_) => return Err("answers under another view".into()),
    };
    o.done()?;
    // a template's screens are views of their own, never under another
    let own = |v: &View| matches!(v, View::Fill | View::Reuse { .. } | View::Change | View::Name);
    if matches!(&view, View::Input { back, .. } if own(back)) {
        return Err("a template under another view".into());
    }
    // the question and the answer are drawn from the run
    match (&view, &run) {
        (View::Question { sel, .. }, Some(r)) if *sel < r.options.len() + 2 => {}
        (View::Answer { .. }, Some(_)) => {}
        (View::Question { .. } | View::Answer { .. }, _) => return Err("a view with no run to show".into()),
        // a change is one more round of a write
        (
            View::Input {
                kind: InputKind::Change, ..
            },
            r,
        ) if !r.as_ref().is_some_and(|r| matches!(r.flow, Flow::Write { .. })) => {
            return Err("a change on a run that is not a write".into());
        }
        _ => {}
    }
    Ok(Hidden {
        cmd,
        view,
        draft,
        cur,
        out,
        picked,
        explore,
        kept,
        run,
        before,
        fill,
        reuse,
        compose_back,
        past,
        asked,
        unfinished,
        asides,
        gone,
        entry,
        by_search,
    })
}
