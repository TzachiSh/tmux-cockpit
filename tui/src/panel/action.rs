//! The action, text, cmd and state files the panel hands its wrapper, and the
//! `--resume` state read back: the Steps after an action (version 1), and a
//! hidden panel ([`HIDE_HEAD`], #278).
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
const HIDE_HEAD: &str = "cockpit-panel-state 10";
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
    if let Some(h) = left(a) {
        Keep::new(a, h, f.into()).write()?;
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
            None => crate::out::err_line("cockpit-tui: a refused send could not come back"),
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

/// What a panel holds, and all that a closed one keeps (#3010): [`held`] takes it from the panel,
/// [`Hidden::json`] writes it, [`read_hidden`] reads it back and [`App::unhide_in`] restores it. Whether
/// there is anything to keep, the text for a tmux buffer and the words about it are asked of it alone.
pub struct Hidden {
    /// The captured command, kept for the wrapper's pane guard, as in a steps resume.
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

/// The screen that a panel left on `v` opens on again: `v`, but for what lies over another screen, and for
/// the lists, which hold nothing and are read again from their folders.
fn screen(v: &View) -> View {
    match under(v) {
        View::History | View::Templates | View::Entry { .. } => View::Compose,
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
    // nothing leads from the box back to any other run
    let run = run.filter(|_| view != View::Compose || compose_back.is_some());
    let changes = matches!(view, View::Reuse { .. } | View::Change | View::Name);
    // the changes to a saved template with no places lead back to its text
    let fills = changes || matches!(view, View::Fill | View::Result { .. });
    Hidden {
        cmd: app.cap.cmd.clone(),
        draft: app.draft.clone(),
        cur: app.cur,
        out: app.out,
        picked: app.picked,
        explore: app.explore,
        kept: app.kept && run.is_some(),
        before: before.filter(|_| run.is_some()),
        fill: app.fill.clone().filter(|_| fills),
        reuse: app.reuse.clone().filter(|_| changes),
        run,
        compose_back,
        view,
    }
}

/// What a panel that ends with an action keeps for the next one: only typed words that were not sent. Those
/// in the box are, unless they or a text made from them go to the pane.
pub fn left(app: &App) -> Option<Hidden> {
    let used = under(&app.view) == &View::Compose || app.action.as_ref().is_some_and(|a| a.text == app.draft);
    let mine = !used && app.other_words();
    let h = held(app);
    let rest = Hidden {
        draft: if mine { h.draft } else { String::new() },
        view: View::Compose,
        kept: false,
        run: None,
        before: None,
        fill: None,
        reuse: None,
        compose_back: None,
        ..h
    };
    (!rest.nothing()).then_some(rest)
}

/// The panel as text for a file, saved at `now` (unix seconds), or `None` when it is too much to keep or
/// could not be read back.
pub fn hide_body(a: &App, now: u64) -> Option<String> {
    held(a).body(&a.pane, now)
}

impl Hidden {
    /// Nothing typed and nothing paid for, on a screen that has nothing of its own. Each field and each
    /// view is named, so a new one is asked about here.
    pub fn nothing(&self) -> bool {
        fn blank(v: &View) -> bool {
            match v {
                View::Compose | View::ExplainAsk { .. } => true,
                View::Input { text, back, .. } => text.trim().is_empty() && blank(back),
                View::Question { .. }
                | View::Result { .. }
                | View::Steps { .. }
                | View::Answer { .. }
                | View::Fill
                | View::Reuse { .. }
                | View::Change
                | View::Name => false,
                // [`screen`] gives none of these
                View::Kinds { .. }
                | View::Busy
                | View::Ask { .. }
                | View::Taken { .. }
                | View::Words { .. }
                | View::Delete { .. }
                | View::More { .. }
                | View::History
                | View::Templates
                | View::Entry { .. }
                | View::Basket { .. }
                | View::Error { .. } => false,
            }
        }
        let Hidden {
            cmd: _,
            view,
            draft,
            cur: _,
            // these say how the next text is written, and are no text
            out: _,
            picked: _,
            explore: _,
            kept: _,
            // a screen that shows a run or goes back to one is not blank
            run: _,
            before: _,
            fill,
            reuse,
            compose_back,
        } = self;
        blank(view) && draft.trim().is_empty() && fill.is_none() && reuse.is_none() && compose_back.is_none()
    }

    /// The file's text. It is read back as the next panel will read it, so one that would be refused is
    /// never written, and its text goes to a tmux buffer.
    fn body(&self, pane: &str, now: u64) -> Option<String> {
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
        });
        if let Some(b) = before {
            j["before"] = json!([view_out(&screen(&b.view))?, run_out(&b.run)]);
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

    /// The answer or the question of the run, each a paid call: the one on screen, under its box or behind
    /// the draft.
    fn talk(&self) -> Option<&View> {
        let shown = match under_box(&self.view) {
            View::Compose => self.compose_back.as_ref(),
            v => Some(v),
        };
        shown.filter(|v| matches!(v, View::Answer { .. } | View::Question { .. }))
    }

    /// The words of a one-line box.
    fn typed(&self) -> &str {
        match &self.view {
            View::Input { text, .. } if !text.trim().is_empty() => text,
            _ => "",
        }
    }

    /// All of it as text, a blank line between.
    pub fn text(&self) -> String {
        let reuse = self.reuse.as_ref().map(Reuse::plain).unwrap_or_default();
        let fill = self.fill.as_ref().filter(|_| self.view == View::Fill);
        let fill = fill.map(Fill::plain).unwrap_or_default();
        let written = match under_box(&self.view) {
            View::Result { text, .. } => text.clone(),
            View::Steps { items, .. } => {
                let one = |s: &Step| {
                    [s.note.as_str(), s.cmd.as_str()]
                        .into_iter()
                        .filter(|x| !x.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                items.iter().map(one).collect::<Vec<_>>().join("\n\n")
            }
            _ => String::new(),
        };
        let talk = self.run.as_ref().zip(self.talk());
        let talk = talk.map(|(r, v)| conversation(r, v)).unwrap_or_default();
        let draft = if self.draft.trim().is_empty() { "" } else { self.draft.as_str() };
        let all = [self.typed(), &reuse, &fill, draft, &written, &talk];
        all.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
    }

    /// What it is, and how each part of it is dropped in the next panel.
    pub fn words(&self) -> (String, String) {
        // ^U empties the text on screen, so words under another view go only from the box
        let (alone, beside) = if self.view == View::Compose {
            ("^U Esc", "^U")
        } else {
            ("^U in the box", "^U in the box")
        };
        let reuse = self.reuse.as_ref();
        let edits = reuse.filter(|r| r.from.is_some());
        let fill = self.fill.as_ref().filter(|_| self.view == View::Fill);
        let shown = under_box(&self.view);
        // the text of a saved template with no places goes back to the list
        let home = if self.fill.is_some() {
            "Esc to the list"
        } else {
            "Esc until the box"
        };
        let parts = [
            (
                reuse.is_some() && edits.is_none(),
                "reusable text",
                "Esc until its text",
                "Esc until its text",
            ),
            (
                edits.is_some(),
                if edits.is_some_and(Reuse::unsaved) {
                    "changed template"
                } else {
                    "template"
                },
                "Esc until the list",
                "Esc until the list",
            ),
            (
                fill.is_some(),
                if fill.is_some_and(|f| f.boxes.touched()) {
                    "filled template"
                } else {
                    "template"
                },
                "Esc to the list",
                "Esc to the list",
            ),
            (!self.typed().is_empty(), "typed line", "^U Esc", "^U"),
            (!self.draft.trim().is_empty(), "words", alone, beside),
            (matches!(shown, View::Result { .. }), "text", home, home),
            (matches!(shown, View::Steps { .. }), "steps", home, home),
            (self.talk().is_some(), "conversation", "Esc until the box", "Esc until the box"),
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
}

/// #2875: `<path>.back`, the [`hide_body`] of the view a send came from, under [`write_state`]'s
/// rules, for cockpit-panel to reopen the panel on the same text when it refuses the send. It
/// lives in the wrapper's private folder, and the wrapper removes it when the send went through.
pub fn write_back(path: &Path, body: &str) -> std::io::Result<()> {
    fresh(Path::new(&format!("{}.back", path.display())), body)
}

/// The view a box or a list lies over: where the person goes back to. A question
/// lies over the view they came from, as More does, the lists of the basket and of the kinds over the draft.
pub fn under(v: &View) -> &View {
    match v {
        View::Ask { back, .. } | View::More { back, .. } | View::Delete { back } => under(back),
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
    let all = log.iter().map(said).chain(ready).collect::<Vec<_>>().join("\n\n");
    sanitize(&strip_escapes(&all))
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
    /// `<action>.words`, for cockpit-panel's status line: what is kept and a tab, then how it is
    /// dropped. A call that is out ends with the panel, and the line says so.
    pub words: String,
}

impl Keep {
    /// All that the panel holds, or `None` when that is nothing (#2900).
    pub fn of(app: &App, path: std::path::PathBuf) -> Option<Self> {
        let h = held(app);
        (!h.nothing()).then(|| Self::new(app, h, path))
    }

    fn new(app: &App, mut h: Hidden, path: std::path::PathBuf) -> Self {
        // ^U empties each box, as the words about it say
        h.cur = h.draft.len();
        if let View::Input { text, cur, .. } = &mut h.view {
            *cur = text.len();
        }
        let (what, how) = h.words();
        let call = if app.view == View::Busy {
            ", the call that was out dropped"
        } else {
            ""
        };
        Self {
            path,
            pane: app.pane.clone(),
            text: h.text(),
            words: format!("{what} kept{call}\t{how}\n"),
            held: (!app.hide_taken).then_some(h),
        }
    }

    /// The state for the pane's slot, stamped `now`.
    pub fn body(&self, now: u64) -> Option<String> {
        self.held.as_ref()?.body(&self.pane, now)
    }

    /// `<action>.draft`, the text, `<action>.words`, then `<action>.keep`, the state, each created fresh at
    /// 0600. The text failing is the error.
    fn write(self) -> std::io::Result<()> {
        let keep = format!("{}.keep", self.path.display());
        // the text first, so a folder with little room left keeps what the person typed; a body
        // that does not fit then leaves the text to the wrapper's buffer
        write_text(&self.path, &self.text)?;
        if let Some(b) = self.body(clock()) {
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
        | View::History
        | View::Templates
        | View::Entry { .. } => {
            return None;
        }
        View::Fill => json!({"v": "fill"}),
        View::Reuse { sel, .. } => json!({"v": "reuse", "sel": sel}),
        View::Change => json!({"v": "change"}),
        View::Name => json!({"v": "name"}),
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
/// file that begins with [`HIDE_HEAD`], for this very pane, at most [`HIDE_AGE`] old, every key in
/// it known and every value in range.
pub fn read_hidden(path: &Path, pane: &str, now: u64) -> Result<Hidden, String> {
    read_body(&read_small(path, HIDE_MAX)?, pane, now)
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
    })
}
