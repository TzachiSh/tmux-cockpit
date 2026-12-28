//! The action, text, cmd and state files the panel hands its wrapper, and the
//! `--resume` state read back: the Steps after an action (version 1), and a
//! hidden panel (version 7, #278).
use super::app::{Action, App, Before, InputKind, KINDS, MAX_DRAFT, MODELS, Resume, Run, Shown, View, boundary};
use super::envelope::{Flow, OutType, Role, Turn};
use super::fill::Fill;
use super::parse::{Opt, Query, Step};
use super::reuse::Reuse;
use crate::board::read_small;
use serde_json::{Map, Value, json};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const STATE_HEAD: &str = "cockpit-panel-state 1";
const STATE_STEPS: usize = 64;
const HIDE_HEAD: &str = "cockpit-panel-state 7";
/// A panel's state carries the draft, the reply and the conversation: an 8000
/// character draft is 32 KiB at most, so this is far over a real one.
pub const HIDE_MAX: u64 = 1024 * 1024;
/// A hidden panel older than this is dropped, not brought back: its screen and
/// its draft are a day stale.
pub const HIDE_AGE: u64 = 24 * 60 * 60;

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

/// `<path>.text` first, then the action line, so the wrapper never reads a
/// line whose text is not there yet. Both are created fresh, never followed.
/// `<path>.cmd` is the command the pane ran when it was captured, for the
/// wrapper to check it still runs before the paste lands.
pub fn write_action(path: &Path, pane: &str, cmd: &str, a: &Action) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.text", path.display())), &sanitize(&a.text))?;
    fresh(
        Path::new(&format!("{}.cmd", path.display())),
        &format!("{}\n", sanitize(cmd).replace('\n', " ")),
    )?;
    fresh(path, &format!("{} {pane}\n", a.verb))
}

/// The panel's action for cockpit-panel at `f`, the action line last, and beside it what the action does
/// not take along ([`left`]). An error leaves none of it, so the panel can go on and try again.
pub fn hand_over(a: &App, f: &Path) -> std::io::Result<()> {
    let Some(act) = &a.action else { return Ok(()) };
    let mut made = vec!["", ".text", ".cmd", ".state", ".basket", ".back"];
    if let Some(w) = left(a) {
        w.keep(f.into()).write()?;
        made.extend([".draft", ".words", ".keep"]);
    }
    let done = {
        // each of these is only a way back: the action goes without it
        let said = |what: &str, r: std::io::Result<()>| {
            if let Err(e) = r {
                crate::out::err_line(format_args!("cockpit-tui: {what}: {e}"));
            }
        };
        if let Some(r) = &a.resume {
            said("cannot write the steps to resume", write_state(f, &a.pane, &a.cap.cmd, r));
        }
        // before the action line: cockpit-panel clears the basket only when this says
        // the send carried it, and only after the paste lands
        if let Some(b) = &a.sent_basket {
            said("the basket will not be cleared after the send", write_basket(f, b));
        }
        // #2875: the view the send came from, for cockpit-panel to reopen on if it refuses the send
        match hide_body(a, clock()) {
            Some(b) => said("a refused send could not come back", write_back(f, &b)),
            None => crate::out::err_line("cockpit-tui: a refused send could not come back: too much to keep"),
        }
        write_action(f, &a.pane, &a.cap.cmd, act)
    };
    match done {
        // from here on a hangup writes none of it again
        Ok(()) => keep_set(None),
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

fn fresh(p: &Path, body: &str) -> std::io::Result<()> {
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

fn state_esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn state_unesc(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            _ => return Err("a bad escape".into()),
        }
    }
    Ok(out)
}

/// `<path>.state`, for the wrapper to hand back with `--resume`: written before
/// the action line, created fresh and never followed, like the other two.
pub fn write_state(path: &Path, pane: &str, cmd: &str, r: &Resume) -> std::io::Result<()> {
    let b = state_body(pane, cmd, r).ok_or(std::io::Error::new(std::io::ErrorKind::InvalidInput, "steps too long to keep"))?;
    fresh(Path::new(&format!("{}.state", path.display())), &b)
}

/// The state file's text, or `None` when [`read_state`] would refuse it.
pub fn state_body(pane: &str, cmd: &str, r: &Resume) -> Option<String> {
    if r.items.len() > STATE_STEPS {
        return None;
    }
    let mut b = format!(
        "{STATE_HEAD}\npane {pane}\ncmd {}\nlabel {}\nsel {}\nverb {}\nrun {}\n",
        state_esc(cmd),
        state_esc(&r.label),
        r.sel,
        r.verb,
        state_esc(&json!(r.run.as_ref().map(run_out)).to_string())
    );
    for (s, d) in r.items.iter().zip(&r.done) {
        let f = [&s.lang, &s.note, &s.cmd].map(|x| state_esc(x));
        b.push_str(&format!("step {}\t{}\t{}\t{}\n", u8::from(*d), f[0], f[1], f[2]));
    }
    (b.len() as u64 <= HIDE_MAX).then_some(b)
}

/// The command and the steps a [`write_state`] file holds, refused unless it is
/// a small regular file of this version, for this very pane.
pub fn read_state(path: &Path, pane: &str) -> Result<(String, Resume), String> {
    let body = read_small(path, HIDE_MAX)?;
    let Some(body) = body.strip_suffix('\n') else {
        return Err("cut short".into());
    };
    let mut lines = body.split('\n');
    if lines.next() != Some(STATE_HEAD) {
        return Err("not a version 1 state file".into());
    }
    let mut field = |key: &str| -> Result<String, String> {
        let l = lines.next().ok_or(format!("no {key} line"))?;
        let v = l
            .strip_prefix(key)
            .and_then(|v| v.strip_prefix(' '))
            .ok_or(format!("{key} expected"))?;
        state_unesc(v)
    };
    if field("pane")? != pane {
        // a pane by its id tells a person nothing (#1407)
        return Err("it is for another pane".into());
    }
    let cmd = field("cmd")?;
    let label = field("label")?;
    let sel: usize = field("sel")?.parse().map_err(|_| "a bad sel".to_string())?;
    let verb = match field("verb")?.as_str() {
        "paste" => "paste",
        "send" => "send",
        _ => return Err("a bad verb".into()),
    };
    let run = match serde_json::from_str(&field("run")?).map_err(|e| format!("not JSON: {e}"))? {
        Value::Null => None,
        v => Some(run_in(v)?),
    };
    let (mut items, mut done) = (vec![], vec![]);
    for l in lines {
        let rest = l.strip_prefix("step ").ok_or("a line that is not a step")?;
        let f: Vec<&str> = rest.split('\t').collect();
        let [d, lang, note, cmd] = f[..] else {
            return Err("a step needs four fields".into());
        };
        done.push(match d {
            "0" => false,
            "1" => true,
            _ => return Err("a bad done mark".into()),
        });
        items.push(Step {
            lang: state_unesc(lang)?,
            note: state_unesc(note)?,
            cmd: state_unesc(cmd)?,
        });
    }
    if items.is_empty() || items.len() > STATE_STEPS || sel >= items.len() {
        return Err("no step to come back to".into());
    }
    Ok((
        cmd,
        Resume {
            label,
            items,
            sel,
            done,
            verb,
            run,
        },
    ))
}

/// A hidden panel, as [`read_hidden`] reads it back: what [`App::unhide_in`] restores.
pub struct Hidden {
    /// The captured command, kept for the wrapper's pane guard, as in a steps resume.
    pub cmd: String,
    pub view: View,
    pub busy_back: Option<View>,
    pub draft: String,
    pub cur: usize,
    pub out: OutType,
    /// The model picked in More, none when the option's stands.
    pub picked: Option<usize>,
    /// Explore first (#416); [`App::unhide_in`] drops it for a pane that is no longer local.
    pub explore: bool,
    /// A write or a fix has had the draft back (#2900), so a panel leaving keeps it no more.
    pub asked: bool,
    /// The history has the text of the run.
    pub kept: bool,
    pub run: Option<Run>,
    pub before: Option<Before>,
    /// The answers to a template, which [`View::Fill`] shows (#2923), or one with no places under its text.
    pub fill: Option<Fill>,
    /// The changes that make a text reusable, which [`View::Reuse`] shows (#3124).
    pub reuse: Option<Reuse>,
    /// The answer a draft was made from (#2979).
    pub compose_back: Option<View>,
}

/// The text of a hidden panel's state file, saved at `now` (unix seconds), or
/// `None` when it cannot be kept: a call is out (Busy), or it tops [`HIDE_MAX`].
/// A Confirm is kept as the view [`under`] it: a resumed panel never
/// opens on a yes.
pub fn hide_body(a: &App, now: u64) -> Option<String> {
    let b = format!(
        "{HIDE_HEAD}\n{}\n",
        hide_json(a, &a.view, (a.run.as_ref(), a.before.as_ref()), a.cur, now)?
    );
    (b.len() as u64 <= HIDE_MAX).then_some(b)
}

/// [`hide_body`]'s JSON, with `view`, `run`, `before` and `cur` as the view, the run, what it goes
/// back to and the draft's cursor.
fn hide_json(a: &App, view: &View, (run, before): (Option<&Run>, Option<&Before>), cur: usize, now: u64) -> Option<Value> {
    let view = under(view);
    let busy_back = match &a.busy_back {
        // a second try goes back to the changes, which are the view kept
        Some(View::Reuse { .. }) => Value::Null,
        Some(v) => view_out(v)?,
        None => Value::Null,
    };
    let mut j = json!({
        "pane": a.pane,
        "saved": now,
        "cmd": a.cap.cmd,
        "draft": a.draft,
        "cur": cur,
        "out": a.out.as_str(),
        "picked": a.picked,
        "explore": a.explore,
        "view": view_out(view)?,
        "busy_back": busy_back,
        "run": run.map(run_out),
    });
    if let Some(b) = before {
        j["before"] = json!([view_out(&b.view)?, run_out(&b.run)]);
    }
    // #2900: written only when true, so a draft no write or fix has had back has no key
    if a.draft_is_asked() {
        j["asked"] = json!(true);
    }
    if a.kept && run.is_some() {
        j["kept"] = json!(true);
    }
    // the answer a draft was made from, which Esc goes back to
    if let (View::Compose, Some(b)) = (view, &a.compose_back) {
        j["compose_back"] = view_out(b)?;
    }
    if let (View::Reuse { .. } | View::Change | View::Name | View::Taken { .. } | View::Words { .. }, Some(r)) = (view, &a.reuse) {
        j["reuse"] = r.state(view_out(&r.back)?)?;
    }
    // a draft kept from under the boxes opens on Compose, which has no answers
    // and changes to a saved template lead back to it
    let fills = matches!(view, View::Fill | View::Result { .. }) || j.get("reuse").is_some();
    if let Some(f) = a.fill.as_ref().filter(|_| fills) {
        j["fill"] = f.state();
    }
    Some(j)
}

/// #2875: `<path>.back`, the [`hide_body`] of the view a send came from, under [`write_state`]'s
/// rules, for cockpit-panel to reopen the panel on the same text when it refuses the send. It
/// lives in the wrapper's private folder, and the wrapper removes it when the send went through.
pub fn write_back(path: &Path, body: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.back", path.display())), body)
}

/// The view a box or a list lies over: where the person goes back to. A confirm and a refused send
/// lie over the view they came from, as More does, the lists of the basket and of the kinds over the draft.
pub fn under(v: &View) -> &View {
    match v {
        View::Confirm { back, .. } | View::Refused { back, .. } | View::More { back, .. } | View::Delete { back } => under(back),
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

/// #2979: the unsent work a panel holds, whatever view is on top. ^C, a hangup, the
/// tmux buffer and the words about them all ask this.
pub struct Work<'a> {
    app: &'a App,
    /// The one-line box with text in it.
    typed: Option<&'a View>,
    /// The changes Claude found for a template (#3124), or those to a saved one.
    reuse: Option<&'a Reuse>,
    /// The answers typed for a template (#2923), and the view they are shown on.
    fill: Option<(&'a Fill, &'a View)>,
    /// The words in the box, also when a model had them (#3192).
    draft: &'a str,
    /// The run without the turn of a call that failed or is out: its text is in the box it went
    /// out from.
    run: Option<Run>,
    before: Option<Before>,
    /// The answer or the question of the run to show, each a paid call.
    talk: Option<&'a View>,
}

/// [`Work`], or `None` when the panel holds none.
pub fn work(app: &App) -> Option<Work<'_>> {
    // a call in flight or failed went out from a view of its own
    let from = match under(&app.view) {
        View::Busy | View::Error { .. } => app.busy_back.as_ref().map(under),
        v => Some(v),
    };
    let from = from.filter(|v| !matches!(v, View::Busy | View::Error { .. }));
    let typed = from.filter(|v| matches!(v, View::Input { text, .. } if !text.trim().is_empty()));
    let changes = matches!(
        from,
        Some(View::Reuse { .. } | View::Change | View::Name | View::Taken { .. } | View::Words { .. })
    );
    let reuse = app.reuse.as_ref().filter(|r| changes && r.unsaved());
    let fill = app.fill.as_ref().filter(|f| f.boxes.touched());
    let fill = fill.zip(from.filter(|v| matches!(v, View::Fill)));
    // steps made from them that went to the pane have used them
    let used = app.draft_is_asked() && matches!(from, Some(View::Steps { done, .. }) if done.contains(&true));
    let draft = if used || app.draft.trim().is_empty() {
        ""
    } else {
        app.draft.as_str()
    };
    let shown = match from.map(under_box) {
        Some(View::Compose) => app.compose_back.as_ref(),
        v => v,
    };
    let talk = shown.filter(|v| match v {
        View::Answer { .. } => app.explain_answered(),
        View::Question { .. } => app.run.is_some(),
        _ => false,
    });
    let (run, before) = app.without_call();
    let w = Work {
        app,
        typed,
        reuse,
        fill,
        draft,
        run,
        before,
        talk,
    };
    let none = typed.is_none() && reuse.is_none() && fill.is_none() && draft.is_empty() && w.talk.is_none();
    (!none).then_some(w)
}

/// What a panel that ends with an action keeps for the next one: the words in the box, unless the text it
/// was about was made from them. From Compose the action was about the words themselves.
pub fn left(app: &App) -> Option<Work<'_>> {
    let used = under(&app.view) == &View::Compose || app.action.as_ref().is_some_and(|a| a.text == app.draft);
    let made = matches!(app.run.as_ref().map(|r| &r.flow), Some(Flow::Write { draft, .. } | Flow::Fix { draft }) if *draft == app.draft);
    let held = !app.draft.trim().is_empty() && !app.draft_is_filled();
    (held && !used && !made).then_some(Work {
        app,
        typed: None,
        reuse: None,
        fill: None,
        draft: &app.draft,
        run: None,
        before: None,
        talk: None,
    })
}

impl Work<'_> {
    /// All of it as text, a blank line between.
    pub fn text(&self) -> String {
        let boxed = match self.typed {
            Some(View::Input { text, .. }) => text.as_str(),
            _ => "",
        };
        let reuse = self.reuse.map(Reuse::plain).unwrap_or_default();
        let fill = self.fill.map(|(f, _)| f.plain()).unwrap_or_default();
        let talk = self.run.as_ref().zip(self.talk);
        let talk = talk.map(|(r, v)| conversation(r, v)).unwrap_or_default();
        let all = [boxed, &reuse, &fill, self.draft, &talk];
        all.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
    }

    /// The view the next panel opens on: the typed line, the changes or the draft, and the
    /// conversation when none of them is on top. A box's cursor is at its end, so ^U empties it.
    fn view(&self) -> View {
        let drafting = under(&self.app.view) == &View::Compose && !self.app.draft.trim().is_empty();
        if let Some((_, v)) = self.fill {
            return v.clone();
        }
        if self.reuse.is_some() {
            if let v @ (View::Change | View::Name) = &self.app.view {
                return v.clone();
            }
            if let View::Taken { .. } = &self.app.view {
                return View::Name;
            }
            return View::Reuse { sel: 0, scroll: Some(0) };
        }
        match (self.typed, self.talk) {
            (Some(View::Input { kind, text, back, .. }), ..) => View::Input {
                kind: *kind,
                text: text.clone(),
                cur: text.len(),
                back: back.clone(),
            },
            (.., Some(v)) if !drafting => v.clone(),
            _ => View::Compose,
        }
    }

    /// What it is, and how each part of it is dropped in the next panel.
    pub fn words(&self) -> (String, String) {
        // ^U empties the text on screen, so words under another view go only from the box
        let (alone, beside) = if self.view() == View::Compose {
            ("^U Esc", "^U")
        } else {
            ("^U in the box", "^U in the box")
        };
        let edits = self.reuse.is_some_and(|r| r.from.is_some());
        let parts = [
            (
                self.reuse.is_some() && !edits,
                "reusable text",
                "Esc until its text",
                "Esc until its text",
            ),
            (edits, "changed template", "Esc until the list", "Esc until the list"),
            (self.fill.is_some(), "filled template", "Esc to the list", "Esc to the list"),
            (self.typed.is_some(), "typed line", "^U Esc", "^U"),
            (!self.draft.is_empty(), "words", alone, beside),
            (self.talk.is_some(), "conversation", "Esc until the box", "Esc until the box"),
        ];
        let held: Vec<_> = parts.into_iter().filter(|p| p.0).collect();
        let names: Vec<_> = held.iter().map(|p| p.1).collect();
        let what = match &names[..] {
            [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
            _ => names.concat(),
        };
        let how = match held[..] {
            [(_, _, alone, _)] => format!("{alone} drops it"),
            _ => held
                .iter()
                .map(|(_, what, _, how)| format!("{how} drops the {what}"))
                .collect::<Vec<_>>()
                .join(", "),
        };
        (what, how)
    }

    /// `<action>.words`, for cockpit-panel's status line: what is kept and a tab, then how it is
    /// dropped. A call that is out ends with the panel, and the line says so.
    pub fn line(&self) -> String {
        let (what, how) = self.words();
        let call = if self.app.view == View::Busy {
            ", the call that was out dropped"
        } else {
            ""
        };
        format!("{what} kept{call}\t{how}\n")
    }

    /// #2900: what a panel leaving with no action keeps for `path`: the hidden panel's body for the
    /// pane's slot, none when another panel holds the slot, with the text beside it, which the
    /// wrapper puts in a tmux buffer when the slot refuses.
    pub fn keep(&self, path: std::path::PathBuf) -> Keep {
        let body = if self.app.hide_taken {
            None
        } else {
            hide_json(
                self.app,
                &self.view(),
                (self.run.as_ref(), self.before.as_ref()),
                self.app.draft.len(),
                0,
            )
        };
        Keep {
            path,
            body,
            text: self.text(),
            words: self.line(),
        }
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
    let all = log.iter().map(said).chain(ready).collect::<Vec<_>>().join("\n\n");
    sanitize(&strip_escapes(&all))
}

/// The draft to keep beside the action file `path`: set by the loop before each
/// frame and by the exit with no action, written once by [`keep_once`].
pub struct Keep {
    pub path: std::path::PathBuf,
    pub body: Option<Value>,
    pub text: String,
    /// [`Work::line`], written before `body`.
    pub words: String,
}

impl Keep {
    /// `<action>.draft`, the text, `<action>.words`, then `<action>.keep`, the body stamped with the time of
    /// this write, when it fits [`HIDE_MAX`], each created fresh at 0600. The text failing is the error.
    fn write(self) -> std::io::Result<()> {
        let keep = format!("{}.keep", self.path.display());
        let now = clock();
        let body = self.body.map(|mut j| {
            j["saved"] = json!(now);
            format!("{HIDE_HEAD}\n{j}\n")
        });
        let body = body.filter(|b| b.len() as u64 <= HIDE_MAX);
        // the text first, so a folder with little room left keeps what the person typed; a body
        // that does not fit then leaves the text to the wrapper's buffer
        write_text(&self.path, &self.text)?;
        if let Some(b) = body {
            // no body with no words beside it: the text then goes to the wrapper's buffer too
            let words = fresh(Path::new(&format!("{}.words", self.path.display())), &self.words);
            let _ = words.and_then(|()| fresh(Path::new(&keep), &b));
        }
        Ok(())
    }
}

/// The time now, in seconds.
fn clock() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

static KEEP: std::sync::Mutex<Option<Keep>> = std::sync::Mutex::new(None);
static KEEPING: AtomicBool = AtomicBool::new(false);
static KEPT: AtomicBool = AtomicBool::new(false);

/// #2900: what a hangup or an exit with no action would keep now; `None` keeps nothing.
pub fn keep_set(k: Option<Keep>) {
    if let Ok(mut g) = KEEP.lock() {
        *g = k;
    }
}

/// `<path>.draft`: what the panel holds, as text, beside a state that brings it back.
pub fn write_text(path: &Path, text: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.draft", path.display())), text)
}

/// #2900: writes what [`keep_set`] holds, once. The exit
/// with no action and the terminal's hangup watch both call it; the second waits at most a second
/// for the first, then returns `None`, as does a call with nothing to keep.
pub fn keep_once() -> Option<std::io::Result<()>> {
    if KEEPING.swap(true, Ordering::SeqCst) {
        for _ in 0..100 {
            if KEPT.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        return None;
    }
    let k = KEEP.lock().ok().and_then(|mut g| g.take());
    let r = k.map(Keep::write);
    KEPT.store(true, Ordering::SeqCst);
    r
}

fn view_out(v: &View) -> Option<Value> {
    Some(match under(v) {
        // `under` gives none of these
        View::Busy
        | View::More { .. }
        | View::Delete { .. }
        | View::Confirm { .. }
        | View::Refused { .. }
        | View::Basket { .. }
        | View::Kinds { .. } => {
            return None;
        }
        View::Fill => json!({"v": "fill"}),
        View::Reuse { sel, .. } => json!({"v": "reuse", "sel": sel}),
        View::Change => json!({"v": "change"}),
        // its file is read again by the next Save
        View::Name | View::Taken { .. } => json!({"v": "name"}),
        // nothing is typed there
        View::Words { .. } => json!({"v": "reuse", "sel": 0}),
        // the lists are read again from their folders
        View::History | View::Templates | View::Entry { .. } => json!({"v": "compose"}),
        View::Compose => json!({"v": "compose"}),
        View::Question { sel, .. } => json!({"v": "question", "sel": sel}),
        View::Input { kind, text, cur, back } => {
            let name = match kind {
                InputKind::Other => "other",
                InputKind::Explain => "explain",
                InputKind::FollowUp => "followup",
                InputKind::Change => "change",
            };
            json!({"v": "input", "kind": name, "text": text, "cur": cur, "back": view_out(back)?})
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
        View::Error { line, hint } => json!({"v": "error", "line": line, "hint": hint}),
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
    json!({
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
        "why": r.why,
        "pending_turn": r.pending_turn,
        "guessed_from": r.guessed_from,
    })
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
    /// A key a file from before it was added does not have: absent is false.
    fn opt_flag(&mut self, k: &str) -> Result<bool, String> {
        match self.0.remove(k) {
            None => Ok(false),
            Some(v) => v.as_bool().ok_or(format!("{k}: not true or false")),
        }
    }
    pub(super) fn list(&mut self, k: &str) -> Result<Vec<Value>, String> {
        list(self.take(k)?).map_err(|e| format!("{k}: {e}"))
    }
    /// A list a file from before it was added does not have: absent is empty.
    fn opt_list(&mut self, k: &str) -> Result<Vec<Value>, String> {
        match self.0.remove(k) {
            None => Ok(vec![]),
            Some(v) => list(v).map_err(|e| format!("{k}: {e}")),
        }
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

fn list(v: Value) -> Result<Vec<Value>, String> {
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
            let kind = match o.text("kind")?.as_str() {
                "other" => InputKind::Other,
                "explain" => InputKind::Explain,
                "followup" => InputKind::FollowUp,
                "change" => InputKind::Change,
                _ => return Err("an unknown box".into()),
            };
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
            if items.is_empty() || items.len() > STATE_STEPS || sel >= items.len() {
                return Err("no step to come back to".into());
            }
            View::Steps { label, items, sel, done }
        }
        "explainask" => View::ExplainAsk { sel: o.num("sel")? },
        "answer" => View::Answer { scroll: o.num("scroll")? },
        "error" => View::Error {
            line: o.text("line")?,
            hint: o.opt_text("hint")?,
        },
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
        // a file from before batches has no index: each question was its own round
        let mut q = list(q)?;
        let at = if q.len() == 4 { num(q.pop().unwrap_or_default())? } else { 0 };
        let [q, opts, ts] = tuple(Value::Array(q))?;
        // a batch's later question follows the one before it
        if at > 0 && qstack.last().is_none_or(|s| s.at + 1 != at) {
            return Err("a question out of its batch".into());
        }
        let (text, options, turns) = (text(q)?, opts_in(opts)?, turns_in(ts)?);
        qstack.push(Shown { text, options, turns, at });
    }
    let mut ahead = vec![];
    for q in o.opt_list("ahead")? {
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
        model: o.text("model")?,
        why: o.text("why")?,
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
/// file of version 7 for this very pane, at most [`HIDE_AGE`] old, every key in
/// it known and every value in range.
pub fn read_hidden(path: &Path, pane: &str, now: u64) -> Result<Hidden, String> {
    let body = read_small(path, HIDE_MAX)?;
    let Some(body) = body.strip_suffix('\n') else {
        return Err("cut short".into());
    };
    let Some((HIDE_HEAD, j)) = body.split_once('\n') else {
        return Err("not a version 7 state file".into());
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
    if now.saturating_sub(saved) > HIDE_AGE {
        return Err(format!("it is older than {} h", HIDE_AGE / 3600));
    }
    let (cmd, draft) = (o.text("cmd")?, o.text("draft")?);
    let cur = boxed(&draft, o.num("cur")?)?;
    let out = out_in(&o.text("out")?)?;
    let picked = o.opt_num("picked")?;
    if picked.is_some_and(|m| m >= MODELS.len()) {
        return Err("an unknown model".into());
    }
    // a panel hidden before #416 kept no toggle: it comes back off
    let explore = o.opt_flag("explore")?;
    // #2900: a write or a fix has had this draft back; the writer leaves the key out when not
    let asked = o.opt_flag("asked")?;
    let kept = o.opt_flag("kept")?;
    let view = view_in(o.take("view")?, false)?;
    let busy_back = match o.take("busy_back")? {
        Value::Null => None,
        v => Some(view_in(v, false)?),
    };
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
    if busy_back.as_ref().is_some_and(own) || matches!(&view, View::Input { back, .. } if own(back)) {
        return Err("a template under another view".into());
    }
    // the question and the answer are drawn from the run
    match (&view, &run) {
        (View::Question { sel, .. }, Some(r)) if *sel < r.options.len().max(1) => {}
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
        busy_back,
        draft,
        cur,
        out,
        picked,
        explore,
        asked,
        kept,
        run,
        before,
        fill,
        reuse,
        compose_back,
    })
}
