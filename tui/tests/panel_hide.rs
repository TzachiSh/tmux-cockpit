//! What a panel keeps for the next one on its pane (#278, #2900): a state file, which `--resume <file> --last kept` brings back as it was.
#[allow(dead_code)] // for its Scratch guard and fixed environment, not write_exec
mod fake;

use cockpit_tui::data::workdir::WorkDir;
use cockpit_tui::panel::action::{Keep, hand_over, held, hide_body, keep_once, keep_set, left, read_hidden, write_text};
use cockpit_tui::panel::app::{App, Asked, Do, InputKind, View};
use cockpit_tui::panel::capture::{Capture, Repo};
use cockpit_tui::panel::commands::Row;
use cockpit_tui::panel::envelope::{Flow, OutType};
use cockpit_tui::panel::fill::Here;
use cockpit_tui::panel::parse::Step;
use cockpit_tui::panel::request::Fail;
use cockpit_tui::panel::reuse::Reuse;
use cockpit_tui::panel::saved::{Item, Key};
use cockpit_tui::panel::template::{Id, Owner};
use cockpit_tui::panel::view::{Came, render};
use cockpit_tui::theme::Theme;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fake::Scratch;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const NOW: u64 = 1_800_000_000;

/// Every `App` here is built under the binary's one environment (#957): the
/// developer's HOME and prompt overrides answer no test. A `claude`
/// command carries the board's facts, as a real Claude Code pane does (#1359).
fn app(cmd: &str) -> App {
    fake::fixed_env();
    let cap = Capture {
        name: "work".into(),
        cmd: cmd.into(),
        path: "/home/u/proj".into(),
        work: WorkDir {
            dir: "/home/u/proj".into(),
            ..Default::default()
        },
        screen: "$ ".into(),
        agent: (cmd == "claude").then(Default::default),
        ..Default::default()
    };
    App::new("%3", cap)
}

fn key(a: &mut App, code: KeyCode) {
    a.key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}

fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        key(a, KeyCode::Char(c));
    }
}

fn note(a: &App) -> Option<&str> {
    let said = a.note.as_ref().map(|n| n.text.as_str());
    a.again().map(|q| q.words.as_str()).or(said)
}

/// A test's directory in the shared guard: removed on return and on a failed
/// assert's unwind alike, so a run leaves nothing in the temp dir.
fn dir(tag: &str) -> Scratch {
    let name = format!("cockpit-panel-hide-{tag}-{}", std::process::id());
    Scratch::fresh(std::env::temp_dir().join(name))
}

fn global(name: &str) -> Id {
    Id {
        owner: Owner::Every,
        name: name.into(),
    }
}

/// The titles of the templates in the Saved prompts list, by its own keys, and the first row picked again.
fn listed(a: &mut App) -> Vec<String> {
    let l = a.saved.as_mut().unwrap();
    let mut all = vec![];
    l.moved(KeyCode::Home, 1);
    while let Some(Key::Template(id)) = l.selected().map(Item::key)
        && all.last() != Some(&id.title())
    {
        all.push(id.title());
        l.moved(KeyCode::Down, 1);
    }
    l.moved(KeyCode::Home, 1);
    all
}

fn screen(a: &App, w: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, 24)).unwrap();
    t.draw(|f| drop(render(f, f.area(), a, &Theme::fixed(), 0))).unwrap();
    t.backend().to_string()
}

/// The body a panel that ends at `NOW` keeps, as `act.state` in a fresh directory; the
/// file lives as long as the guard.
fn saved(a: &App, tag: &str) -> (Scratch, PathBuf) {
    let d = dir(tag);
    let body = cockpit_tui::panel::action::hide_body(a, NOW).expect("kept");
    let p = put(&d, &body);
    (d, p)
}

/// The body's one line, to put something odd in.
fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body.split_once('\n').unwrap().1).unwrap()
}

fn put(d: &Path, body: &str) -> PathBuf {
    let p = d.join("act.state");
    std::fs::write(&p, body).unwrap();
    p
}

/// The body at `p` as cockpit-panel keeps it for a pane, with no claude, folder or text.
fn tail(p: &Path) -> PathBuf {
    let body = std::fs::read_to_string(p).unwrap();
    std::fs::write(p, body + "\n\0").unwrap();
    p.into()
}

/// The file, and a new panel on it, as after a refused send. A panel that closes keeps the same, with the
/// cursor at the draft's end.
fn round(a: &mut App, tag: &str) -> App {
    let (_d, p) = saved(a, tag);
    let mut b = app(&a.cap.cmd);
    b.templates = a.templates.clone();
    b.unhide_in(read_hidden(&p, "%3", NOW + 5).unwrap(), None);
    assert_eq!(b.view, a.view, "{tag}: the view comes back");
    assert_eq!(
        cockpit_tui::panel::action::hide_body(&b, NOW),
        cockpit_tui::panel::action::hide_body(a, NOW),
        "{tag}: the draft, the model, the run and the reply come back too"
    );
    assert!(
        b.action.is_none() && !b.pending && b.req.is_none() && !b.quit,
        "{tag}: nothing is sent, inserted or asked on the way back"
    );
    assert!(note(&b).unwrap().starts_with("back where you left it"), "{tag}");
    b
}

/// The next panel opens on `draft`, which was in Compose while another text went to the pane. An answer that
/// the panel was on is the last answer there.
fn draft_left(a: &App, draft: &str) {
    let h = left(a).expect("a draft is left");
    let answer = a.run.as_ref().filter(|r| r.answered());
    assert_eq!((h.draft.as_str(), h.past.as_ref().map(|p| &p.run)), (draft, answer));
    assert!(answer.is_some() || h.text() == draft, "{}", h.text());
    let mut b = app(&a.cap.cmd);
    b.unhide_in(h, None);
    assert_eq!((&b.view, b.draft.as_str(), b.fill.is_none()), (&View::Compose, draft, true));
}

fn wrote(a: &mut App, reply: &str) {
    typ(a, "write it");
    key(a, KeyCode::Enter);
    a.reply(Ok(reply.into()));
}

fn asked(a: &mut App) {
    act(a, Do::Ask);
    key(a, KeyCode::Char('1'));
    a.reply(Ok("All fine.\n<prompt>theirs</prompt>".into()));
}

/// The way a person has to a one-line box from the screen they are on.
fn open_box(a: &mut App, kind: InputKind) {
    match kind {
        InputKind::Change => act(a, Do::Change),
        InputKind::FollowUp => act(a, Do::Follow),
        InputKind::Explain => {
            if a.view == View::Compose {
                act(a, Do::Ask);
            }
            typ(a, "5");
        }
        InputKind::Other => {
            let n = a.run.as_ref().unwrap().options.len() + 1;
            typ(a, &n.to_string());
        }
    }
}

/// A button of the row on a result, or of its More, and Enter on it (#3117).
fn act(a: &mut App, what: Do) {
    let there = |n: Option<usize>| n.unwrap_or_else(|| panic!("{what:?} is not there"));
    // boxes above the row come before its second button
    let tabs = |n: usize, a: &mut App| {
        while a.lit != n {
            key(a, KeyCode::Tab);
        }
        key(a, KeyCode::Enter);
    };
    let row = a.buttons(&a.view);
    let n = row.iter().position(|b| b.act == what);
    if n.is_none() {
        let more = row.iter().position(|b| b.act == Do::More);
        let held = there(a.more(&a.view).iter().position(|b| b.act == what));
        tabs(there(more), a);
        (0..held).for_each(|_| key(a, KeyCode::Tab));
        return key(a, KeyCode::Enter);
    }
    // round to the first, then on: a Tab also ends a question
    while a.lit != 0 {
        key(a, KeyCode::BackTab);
    }
    tabs(there(n), a);
}

/// Another kind of text, from the list in More on Compose (#3108).
fn pick(a: &mut App, out: OutType) {
    act(a, Do::Kind);
    let at = a.kinds().iter().position(|k| k.out == out).unwrap();
    while a.view != (View::Kinds { sel: at }) {
        key(a, KeyCode::Down);
    }
    key(a, KeyCode::Enter);
    assert_eq!((&a.view, a.out), (&View::Compose, out));
}

/// #3108: the list changes no kind by itself, a picked one holds for one text, and on a Claude pane
/// the main button on what it gave writes the same words as a prompt.
#[test]
fn a_picked_kind_holds_for_one_text_and_offers_a_prompt() {
    let mut a = app("claude");
    typ(&mut a, "find it");
    act(&mut a, Do::Kind);
    typ(&mut a, "quick 2");
    key(&mut a, KeyCode::Esc);
    assert_eq!((a.out, a.draft.as_str(), a.quit), (OutType::Prompt, "find it", false));
    // a pasted line's end, which comes with the keys beside it, and an Enter held after it write nothing
    a.frame(100);
    a.wait.end();
    for (at, came, draft) in [
        (200, Came::First, "find it\n"),
        (240, Came::Alone, "find it\n"),
        (250, Came::First, "find it\n"),
    ] {
        a.key_at(KeyEvent::from(KeyCode::Enter), at, came);
        assert_eq!((&a.view, a.draft.as_str()), (&View::Compose, draft), "at {at}");
    }
    key(&mut a, KeyCode::Backspace);
    pick(&mut a, OutType::Command);
    key(&mut a, KeyCode::Enter);
    a.reply(Ok("<command lang=\"bash\">grep -rn it .</command>".into()));
    assert!(matches!(a.view, View::Steps { .. }) && a.picked(), "{:?}", a.view);
    assert_eq!(a.out, OutType::Prompt, "the next text is a prompt again");
    a.frame(1000);
    // the last one was read late: no look before it found the queue empty
    for (look, held) in [(1748, 1749), (2497, 2498), (3247, 9000)] {
        a.wait.no_input(look, false);
        a.key_at(KeyEvent::from(KeyCode::Enter), held, Came::Alone);
        assert!(
            matches!(a.view, View::Steps { .. }),
            "an Enter pressed while waiting, or held, spends nothing"
        );
    }
    a.wait.no_input(9750, false);
    a.key_at(KeyEvent::from(KeyCode::Enter), 9751, Came::Alone);
    let flow = a.run.as_ref().map(|r| r.flow.clone());
    let (draft, out) = ("find it".to_string(), OutType::Prompt);
    assert_eq!((&a.view, flow), (&View::Busy, Some(Flow::Write { draft, out })));
    // a digit on a question starts a call too, and Enter does on an error, so one still held is not taken
    let mut held_then_new = |reply: Result<String, Fail>, k: KeyCode, at: u64| {
        a.frame(at);
        a.reply(reply);
        a.frame(at + 10);
        let shown = a.view.clone();
        for held in [at + 20, at + 700, at + 1400] {
            a.wait.no_input(held - 1, false);
            a.key_at(KeyEvent::from(k), held, Came::Alone);
            assert_eq!(a.view, shown, "a held {k:?} starts no call");
        }
        // nor does a paste that comes with no marks, and a note says why
        for (pasted, now) in [(KeyCode::Enter, at + 2200), (k, at + 3000)] {
            a.wait.no_input(now, false);
            a.key_at(KeyEvent::from(KeyCode::Down), now + 1, Came::Alone);
            a.key_at(KeyEvent::from(pasted), now + 1, Came::After);
            assert_eq!(a.view, shown, "a pasted {pasted:?} presses nothing, and what moved goes back");
            assert!(note(&a).unwrap().contains("they did nothing"));
        }
        a.wait.no_input(at + 3800, false);
        a.key_at(KeyEvent::from(k), at + 3801, Came::Alone);
        assert_eq!(a.view, View::Busy, "a new {k:?} does");
    };
    held_then_new(
        Ok("<question>Where?</question><option>src</option>".into()),
        KeyCode::Char('1'),
        20_000,
    );
    held_then_new(Err(Fail::Timeout), KeyCode::Enter, 30_000);
    a.reply(Ok("<prompt>Find it.</prompt>".into()));
    assert!(matches!(a.view, View::Result { .. }) && !a.picked(), "{:?}", a.view);
    // a pasted Tab moves the light no more than its line's end presses it, and one held down does
    for (k, came, lit) in [
        (KeyCode::Tab, Came::Alone, 1),
        (KeyCode::Enter, Came::After, 0),
        (KeyCode::Tab, Came::After, 0),
        (KeyCode::Tab, Came::Alone, 1),
        (KeyCode::Tab, Came::After, 2),
    ] {
        a.key_at(KeyEvent::from(k), 50_000, came);
        assert_eq!((a.lit, a.quit), (lit, false), "{k:?} {came:?}");
    }
}

/// Compose, a draft, then Enter, and the reply the fake claude gave.
fn replied(draft: &str, reply: &str) -> App {
    let mut a = app("bash");
    assert_eq!(a.view, View::Compose);
    typ(&mut a, draft);
    key(&mut a, KeyCode::Enter);
    assert_eq!(a.view, View::Busy);
    a.reply(Ok(reply.into()));
    a
}

/// The panel that opens again after a step of `a` went holds what is kept for the next one: a panel that is
/// killed before it opens loses nothing, and the step is marked in both. After a refused send it is not.
fn comes_back(a: &App, at: &str) -> cockpit_tui::panel::action::Hidden {
    let View::Steps { sel, .. } = a.view else {
        panic!("{at}: {:?}", a.view)
    };
    let kept = left(a).unwrap_or_else(|| panic!("{at}: nothing is kept"));
    let d = dir("back");
    let p = put(&d, &hide_body(a, NOW).unwrap());
    for (last, sent) in [
        ("ok:paste", true),
        ("pasted:Enter not pressed", true),
        ("failed:the pane is gone", false),
    ] {
        let mut b = app("bash");
        b.resumed(&p, last, NOW, &d.join("act"));
        let View::Steps { done, .. } = &b.view else {
            panic!("{at}: {:?}", b.view)
        };
        assert_eq!(done[sel], sent, "{at}, {last}");
        let now = held(&b);
        if sent {
            assert_eq!((&now.view, &now.draft, now.text()), (&kept.view, &kept.draft, kept.text()), "{at}");
        } else {
            assert_eq!((&now.view, &now.draft, now.text()), (&a.view, &a.draft, held(a).text()), "{at}");
        }
    }
    kept
}

/// #2900: a write that fails leaves its draft the person's unsent text; one whose text came back
/// does not. The words are kept for the next panel both ways, until a text made from them goes to the pane.
#[test]
fn a_failed_call_leaves_the_draft_unsent() {
    let mut a = app("bash");
    typ(&mut a, "list the files");
    key(&mut a, KeyCode::Enter);
    assert_eq!(a.view, View::Busy);
    a.reply(Err(cockpit_tui::panel::request::Fail::Timeout));
    let mut b = replied("list the files", "<text>ls</text>");
    for x in [&a, &b] {
        assert!(held(x).text().starts_with("list the files"));
    }
    act(&mut b, Do::Put);
    assert!(b.action.is_some() && left(&b).is_none(), "the text went to the pane");
    let mut c = replied("list the files", "<command lang=\"bash\">ls</command>");
    act(&mut c, Do::Put);
    for (last, words) in [("failed:gone", "list the files"), ("ok:paste", "")] {
        let mut d = app("bash");
        let dir = dir("step");
        let p = put(&dir, &hide_body(&c, NOW).expect("the steps come back"));
        d.resumed(&p, last, NOW, &dir.join("act"));
        assert_eq!(d.draft, words, "a step {last}");
    }
}

/// Each key that would lose a draft typed and never sent asks first, on an answer and on a text that
/// came back. A text written from the draft does not ask (#2921).
#[test]
fn a_draft_never_sent_is_lost_only_after_a_question() {
    let drafted = || {
        let mut a = app("bash");
        typ(&mut a, "my words");
        a
    };
    let result = || {
        let mut a = drafted();
        a.view = View::Result {
            label: "Prompt".into(),
            text: "theirs".into(),
            scroll: 0,
        };
        round(&mut a, "unsent")
    };
    let answer = || {
        let mut e = drafted();
        act(&mut e, Do::Ask);
        key(&mut e, KeyCode::Char('1'));
        e.reply(Ok("Fine.\n<prompt>theirs</prompt>".into()));
        e
    };
    // another text goes to the pane at once, and the next panel has the draft
    type Goes = fn(&mut App);
    let (put, send): (Goes, Goes) = (|a| act(a, Do::Put), |a| act(a, Do::Send));
    for (i, (mut a, go)) in [(result(), put), (result(), send), (answer(), put), (answer(), send)]
        .into_iter()
        .enumerate()
    {
        go(&mut a);
        if a.action.is_none() {
            act(&mut a, Do::Put);
        }
        assert_eq!(a.action.as_ref().map(|x| x.text.as_str()), Some("theirs"), "{i}");
        draft_left(&a, "my words");
    }
    let (mut b, mut e) = (result(), answer());
    // Enter on the question, and Esc, are no yes
    let asks = |a: &mut App, press: &mut dyn FnMut(&mut App)| {
        let was = a.view.clone();
        for no in [KeyCode::Enter, KeyCode::Esc] {
            press(a);
            assert!(matches!(a.view, View::Ask { what: Asked::Words, .. }), "{:?}", a.view);
            key(a, no);
            assert_eq!((a.draft.as_str(), a.quit, &a.view), ("my words", false, &was));
        }
        press(a);
    };
    asks(&mut e, &mut |a| act(a, Do::Edit));
    asks(&mut b, &mut |a| act(a, Do::Edit));
    for a in [&mut b, &mut e] {
        act(a, Do::Yes);
        assert_eq!((a.draft.as_str(), &a.view), ("theirs", &View::Compose));
    }
    let mut w = replied("my words", "<text>theirs</text>");
    act(&mut w, Do::Edit);
    assert_eq!(w.draft, "theirs");
    // the box holds that very text already
    let (mut b, mut e) = (result(), answer());
    (b.draft, e.draft) = ("theirs".into(), "theirs".into());
    act(&mut b, Do::Edit);
    act(&mut e, Do::Edit);
    assert_eq!((&b.view, &e.view), (&View::Compose, &View::Compose));
    // words that a text was written from are still theirs beside an answer to something else
    let mut w = replied("my words", "<text>theirs</text>");
    key(&mut w, KeyCode::Esc);
    act(&mut w, Do::Ask);
    key(&mut w, KeyCode::Char('1'));
    w.reply(Ok("Fine.\n<prompt>theirs</prompt>".into()));
    asks(&mut w, &mut |a| act(a, Do::Edit));
}

#[test]
fn compose_comes_back_with_its_draft_cursor_type_and_model() {
    let mut a = app("bash");
    typ(&mut a, "fix the tests");
    key(&mut a, KeyCode::Left);
    key(&mut a, KeyCode::Left);
    pick(&mut a, OutType::Prompt);
    act(&mut a, Do::Model);
    key(&mut a, KeyCode::Esc);
    let b = round(&mut a, "compose");
    assert_eq!((b.draft.as_str(), b.cur), ("fix the tests", 11));
    assert_eq!((b.out, b.picked), (OutType::Prompt, Some(1)));
    // with no model picked the option as it is now counts, for the draft and for a conversation
    a.picked = None;
    key(&mut a, KeyCode::Enter);
    a.reply(Ok("<question>Which ones?</question>".into()));
    let (_d, p) = saved(&a, "option");
    let mut b = app("bash");
    b.model = 3;
    b.unhide_in(read_hidden(&p, "%3", NOW + 5).unwrap(), None);
    assert_eq!((b.write_route().model.as_str(), b.run.unwrap().model.as_str()), ("opus", "opus"));
}

#[test]
fn the_state_is_per_pane_private_and_never_overwritten() {
    let mut a = app("bash");
    typ(&mut a, "my words");
    let d = dir("pane");
    // the pane's kept file, which the panel writes itself (#3428): the state, the claude, the folder and the text
    let kept = d.join("1:2-3.kept");
    cockpit_tui::panel::save::open(&kept);
    a.kept_file = Some(kept.clone());
    keep_set(Keep::of(&a, d.join("act")));
    keep_once().unwrap().unwrap();
    assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);
    let all = std::fs::read_to_string(&kept).unwrap();
    let (state, rest) = all.split_at(all.match_indices('\n').nth(1).unwrap().0 + 1);
    assert!(rest.starts_with("pane:\n\0") && rest.ends_with("my words"), "{rest:?}");
    let (p, text) = (d.join("act.keep"), d.join("act.draft"));
    std::fs::write(&p, state).unwrap();
    assert!(!text.exists(), "the text is in the kept file, and in no other");
    // a file that another panel wrote since is not written over
    std::fs::write(&kept, "another panel's").unwrap();
    assert!(cockpit_tui::panel::save::put(&kept, Some("mine")).is_err());
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "another panel's");
    // no pane id: it tells a person nothing (#1407)
    assert_eq!(read_hidden(&p, "%4", 0).err().unwrap(), "it is for another pane");
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    assert!(read_hidden(&p, "%3", now).is_ok());
    // the text of a panel that can't keep its state goes beside the action
    write_text(&d.join("act"), "my words").unwrap();
    assert_eq!(std::fs::metadata(&text).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(write_text(&d.join("act"), "x").is_err(), "created new, never over a file");
    assert_eq!(std::fs::read_to_string(&text).unwrap(), "my words");
}

/// #2970: a changed form that ^C closes comes back as it was, with the line that was being typed,
/// and the text beside it can be read. A state no form could have written is refused, and a
/// template of the same name is replaced only after a yes.
#[test]
fn a_changed_template_form_is_kept_when_the_panel_ends() {
    let d = dir("form");
    std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o700)).unwrap();
    let file = d.join("mine.json");
    std::fs::write(&file, template("mine", "3")).unwrap();
    let mut a = app("bash");
    (a.view, a.reuse) = (View::Reuse { sel: 0, scroll: None }, Some(edit(&template("mine", "3"))));
    act(&mut a, Do::Correct);
    // `~` is ^U: the place's name and question come filled in
    for c in "~version\t~איזו גרסה\u{200f} \"one\"?\u{200f}".chars() {
        match c {
            '\t' => key(&mut a, KeyCode::Tab),
            '~' => ctrl(&mut a, 'u'),
            c => key(&mut a, KeyCode::Char(c)),
        }
    }
    ctrl(&mut a, 'c');
    assert!(a.quit, "^C asks nothing");
    let k = Keep::of(&a, "x".into()).unwrap();
    let (body, text) = (k.body(NOW), k.text);
    for part in ["name: mine", "place: rel", "Place: version", "איזו גרסה \"one\"?", "v<<rel>>beta"] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let body = json(&body.unwrap());
    let read = |j: &serde_json::Value| {
        let p = d.join("act.state");
        let _ = std::fs::remove_file(&p);
        put(&d, &format!("cockpit-panel-state 12\n{j}\n"));
        read_hidden(&p, "%3", NOW)
    };
    let mut b = app("bash");
    b.templates = Some(d.to_path_buf());
    b.unhide_in(read(&body).unwrap(), None);
    assert_eq!(held(&b).text(), text);
    assert!(note(&b).unwrap().contains(": changed template"));
    std::fs::write(&file, "old").unwrap();
    act(&mut b, Do::Keep);
    act(&mut b, Do::Name);
    act(&mut b, Do::Save);
    assert!(matches!(b.view, View::Taken { .. }), "{:?}", b.view);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
    for (at, odd) in [
        ("/reuse/from/0/1", serde_json::json!("../mine")),
        ("/reuse/from/1", serde_json::json!("{}")),
        ("/reuse/edits/0/1", serde_json::json!("1 b")),
        ("/reuse/mine", serde_json::json!([[[0, 9999]]])),
        ("/reuse/one/0", serde_json::json!(7)),
        ("/reuse", serde_json::json!(null)),
    ] {
        let mut j = body.clone();
        *j.pointer_mut(at).unwrap_or_else(|| panic!("{at} in {body}")) = odd;
        assert!(read(&j).is_err(), "{at}");
    }
    // whatever its keys leave of a saved one comes back: a value a place that was taken back joined to
    // its neighbour, a default longer than a box takes, a question of marks alone, a name with `_` and
    // a place picked in a `[hidden]` that the file has as text (#3179)
    let long = "x".repeat(9000);
    for (default, keys) in [
        ("3", " "),
        ("a password: [hidden] b", " "),
        (long.as_str(), " "),
        ("3", "\n\t~\u{200f}"),
        (long.as_str(), "\n~n\n"),
    ] {
        let mut a = app("bash");
        (a.view, a.reuse) = (View::Reuse { sel: 0, scroll: None }, Some(edit(&template("my_t", default))));
        for c in keys.chars() {
            match c {
                '\n' if matches!(a.view, View::Reuse { .. }) => act(&mut a, Do::Correct),
                '\n' => act(&mut a, Do::Keep),
                '\t' => key(&mut a, KeyCode::Tab),
                '~' => ctrl(&mut a, 'u'),
                c => key(&mut a, KeyCode::Char(c)),
            }
        }
        if let Some(at) = default.find("hidden") {
            let r = a.reuse.as_mut().unwrap();
            r.pick(&(1 + at..1 + at + 6)).unwrap();
            r.one.as_mut().unwrap().boxes.all[0].text = "what".into();
            r.close(true).unwrap();
            assert!(r.plain().contains("password: [<<what>>]"), "{}", r.plain());
        }
        let j = json(&hide_body(&a, NOW).unwrap());
        let back = read(&j).unwrap_or_else(|e| panic!("{keys:?}: {e}")).reuse.unwrap();
        assert_eq!(back.plain(), a.reuse.unwrap().plain(), "{keys:?}");
    }
    // #3238: Esc on a form goes to the list at once. The row says it is not finished and opens it again, in
    // the next panel too. A second one, or another text in its file, sends its words to a tmux buffer
    for n in ["mine", "other"] {
        std::fs::write(d.join(format!("{n}.json")), template(n, "3")).unwrap();
    }
    let open = |a: &mut App, name: &str, by: Do| {
        a.saved.as_mut().unwrap().pick(&Key::Template(global(name)));
        act(a, by);
    };
    let marked = |a: &App| {
        let rows = a.saved.as_ref().unwrap().lines(80, &Theme::fixed());
        let rows = rows.iter().map(|(l, _)| l.to_string());
        rows.filter(|l| l.contains("not finished")).collect::<Vec<_>>()
    };
    for by in [Do::Use, Do::Rework] {
        let mut a = app("bash");
        a.templates = Some(d.to_path_buf());
        act(&mut a, Do::Saved);
        let typed = |a: &mut App| {
            if by == Do::Use {
                typ(a, "77")
            } else {
                key(a, KeyCode::Char(' '))
            }
            let plain = a.fill.as_ref().map(|f| f.plain());
            let plain = plain.or(a.reuse.as_ref().map(Reuse::plain)).unwrap();
            key(a, KeyCode::Esc);
            assert_eq!(a.view, View::Saved, "{by:?}");
            plain
        };
        open(&mut a, "mine", by);
        let first = typed(&mut a);
        assert!(marked(&a).len() == 1 && marked(&a)[0].contains("mine"), "{:?}", marked(&a));
        // the panel that has only that is for the pane of now, and typed answers are for the one of then,
        // also when it was closed on them
        if by == Do::Use {
            open(&mut a, "mine", by);
            assert!(!Keep::of(&a, "x".into()).unwrap().own);
            key(&mut a, KeyCode::Esc);
        }
        key(&mut a, KeyCode::Esc);
        assert!(!Keep::of(&a, "x".into()).unwrap().own);
        let (_s, p) = saved(&a, "unfinished");
        let mut b = app("vim");
        b.templates = a.templates.clone();
        b.unhide_file(&tail(&p), NOW + 5, &p);
        assert_eq!(b.cap.cmd, "vim");
        act(&mut b, Do::Saved);
        open(&mut b, "mine", by);
        let of = b.of_text().map(|of| of.cmd.as_str());
        assert_eq!(of, (by == Do::Use).then_some("bash"));
        assert_eq!(
            b.fill.as_ref().map(|f| f.plain()).or(b.reuse.as_ref().map(Reuse::plain)),
            Some(first.clone())
        );
        key(&mut b, KeyCode::Esc);
        open(&mut b, "other", by);
        let second = typed(&mut b);
        assert!(marked(&b).len() == 1 && marked(&b)[0].contains("other"), "{:?}", marked(&b));
        assert_eq!(b.gone, [first.clone()]);
        std::fs::write(d.join("other.json"), template("other", "4")).unwrap();
        key(&mut b, KeyCode::Esc);
        act(&mut b, Do::Saved);
        assert!(marked(&b).is_empty() && b.unfinished.is_none());
        assert_eq!(b.gone, [first, second]);
        std::fs::write(d.join("other.json"), template("other", "3")).unwrap();
    }
    // a place made by hand is opened again by both buttons of its text, and Claude can still be asked there,
    // which keeps it. When the text is deleted the changes go with it, and none of it to a tmux buffer
    let mut a = app("bash");
    let history = d.join("history");
    std::fs::create_dir(&history).unwrap();
    std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o700)).unwrap();
    (a.history, a.templates) = (Some(Ok(history)), Some(d.to_path_buf()));
    wrote(&mut a, "<prompt>Run make check on api now</prompt>");
    a.cap.history_keep = Some("9".into());
    assert!(!a.keep_written(), "{:?}", note(&a));
    let text = a.view.clone();
    let made = |a: &App| a.reuse.as_ref().unwrap().plan().unwrap().marked(["<", ">"]);
    for (end, name) in [(KeyCode::Home, "first"), (KeyCode::End, "last")] {
        act(&mut a, Do::Place);
        key(&mut a, end);
        key(&mut a, KeyCode::Enter);
        ctrl(&mut a, 'u');
        typ(&mut a, name);
        key(&mut a, KeyCode::Enter);
        key(&mut a, KeyCode::Esc);
        assert_eq!(a.view, text);
    }
    act(&mut a, Do::Reuse);
    assert_eq!(
        (made(&a).as_str(), a.view == View::Busy),
        ("<first> make check on api <last>", false)
    );
    let all = a.buttons(&a.view);
    let ask = all.iter().find(|b| b.act == Do::Again).unwrap();
    assert!(ask.twice && ask.line.contains("paid call"), "{}", ask.line);
    act(&mut a, Do::Again);
    assert_eq!(a.view, View::Busy);
    let place = "<edit kind=\"place\"><old>api</old><new>part</new><question>Which?</question><why>w</why></edit>";
    a.reply(Ok(format!("<edits>{place}</edits>")));
    assert_eq!(made(&a), "<first> make check on <part> <last>");
    key(&mut a, KeyCode::Esc);
    key(&mut a, KeyCode::Esc);
    act(&mut a, Do::Saved);
    assert_eq!(marked(&a).len(), 1);
    // a history that can't be read, whole or in one file, can't say that the text is gone
    let history = d.join("history");
    let mode = |m| std::fs::set_permissions(&history, std::fs::Permissions::from_mode(m)).unwrap();
    let kept = std::fs::read_dir(&history).unwrap().next().unwrap().unwrap().path();
    let (aside, bad) = (d.join("aside"), history.join("1000000000000-7.json"));
    std::fs::rename(&kept, &aside).unwrap();
    std::fs::write(&bad, "{").unwrap();
    for m in [0o700, 0o755] {
        mode(m);
        a.view = View::Compose;
        act(&mut a, Do::Saved);
        assert!(a.unfinished.is_some(), "{m:o}: {:?}", note(&a));
    }
    mode(0o700);
    std::fs::remove_file(&bad).unwrap();
    // one that fell out, or that another panel deleted, takes its changes with it, in the next panel too
    let mut b = app("bash");
    b.history.clone_from(&a.history);
    b.unhide_in(read(&json(&hide_body(&a, NOW).unwrap())).unwrap(), None);
    b.view = View::Compose;
    act(&mut b, Do::Saved);
    assert!(b.unfinished.is_none() && b.gone.is_empty(), "{:?}", note(&b));
    std::fs::rename(&aside, &kept).unwrap();
    a.view = View::Compose;
    act(&mut a, Do::Saved);
    typ(&mut a, "make check");
    act(&mut a, Do::Delete);
    act(&mut a, Do::Gone);
    assert!(a.unfinished.is_none() && a.gone.is_empty(), "{:?}", note(&a));
    assert!(
        note(&a).unwrap().starts_with("deleted; your unfinished changes went"),
        "{:?}",
        note(&a)
    );
    // the changes to a template with no places stay while the list only can't show it: another project's pane, or no word from git. They go when it is deleted here
    let own = d.join("own").to_str().unwrap().to_string();
    let pane = |a: &mut App, at: &str| {
        a.cap.work.dir = at.into();
        a.cap.repo = Repo::start(at, "", Duration::from_secs(20));
        a.cap.repo.get();
    };
    for dir in ["own", "else", "projects"] {
        std::fs::create_dir(d.join(dir)).unwrap();
    }
    for owner in [Owner::Every, Owner::Only(own.clone())] {
        let id = Id {
            owner,
            name: "plain".into(),
        };
        std::fs::create_dir_all(id.owner.dir(&d)).unwrap();
        for dir in [d.join("projects"), id.owner.dir(&d)] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = serde_json::json!({"schema_version": 1, "name": "plain", "description": "about", "body": ["Ship api now"], "vars": []});
        std::fs::write(id.file(&d), file.to_string()).unwrap();
        let mut a = app("bash");
        a.templates = Some(d.to_path_buf());
        pane(&mut a, &own);
        act(&mut a, Do::Saved);
        a.saved.as_mut().unwrap().pick(&Key::Template(id.clone()));
        act(&mut a, Do::Use);
        act(&mut a, Do::Place);
        key(&mut a, KeyCode::Enter);
        typ(&mut a, "first");
        key(&mut a, KeyCode::Enter);
        key(&mut a, KeyCode::Esc);
        key(&mut a, KeyCode::Esc);
        assert_eq!((marked(&a).len(), a.unfinished.is_some()), (1, true), "{:?}", note(&a));
        let mut a = read(&json(&hide_body(&a, NOW).unwrap()))
            .map(|h| {
                let mut b = app("bash");
                b.templates = Some(d.to_path_buf());
                b.unhide_in(h, None);
                b
            })
            .unwrap();
        for at in [d.join("else").to_str().unwrap(), "", &own] {
            pane(&mut a, at);
            a.view = View::Compose;
            act(&mut a, Do::Saved);
            assert!(a.unfinished.is_some(), "in {at:?}: {:?}", note(&a));
        }
        a.saved.as_mut().unwrap().pick(&Key::Template(id.clone()));
        act(&mut a, Do::Delete);
        act(&mut a, Do::Gone);
        assert!(a.unfinished.is_none() && a.gone.is_empty(), "{:?}", note(&a));
    }
}

/// A saved template's file: `rel` is a place in `v<<rel>>beta`.
fn template(name: &str, default: &str) -> String {
    serde_json::json!({
        "schema_version": 1, "name": name, "description": "", "body": ["v", {"var": "rel"}, "beta"],
        "vars": [{"name": "rel", "question": "Which?", "default": default, "folder": false}],
    })
    .to_string()
}

/// The changes to the saved template `file`, as `^E` opens it.
fn edit(file: &str) -> Reuse {
    let name = serde_json::from_str::<serde_json::Value>(file).unwrap()["name"]
        .as_str()
        .unwrap()
        .to_string();
    Reuse::edit_saved(&global(&name), file.into(), Here::default()).unwrap()
}

/// #2979: what a panel holds comes back whatever lies on top as it ends: a draft made from an
/// answer with that answer behind it, an answer, a form. ^C and a killed panel keep it for the
/// next panel, and a slot that is taken gives it as text. The words name each part.
#[test]
fn the_work_under_any_view_is_kept_each_way_out() {
    let said = "הכל תקין\u{200f} (All\u{1b}[31m fine\u{7}).";
    // the text is for a paste: no control character in it, and no mark
    let shown = "הכל תקין (All fine).";
    let boxed = |a: &mut App, top: &str| {
        let back = Box::new(a.view.clone());
        match top {
            "confirm" => {
                a.view = View::Ask {
                    what: Asked::Lines {
                        text: "x\ny".into(),
                        send: true,
                    },
                    back,
                    scroll: 0,
                }
            }
            "refused" => {
                a.view = View::Ask {
                    what: Asked::Refused {
                        lines: vec!["why".into()],
                        verb: "paste",
                        front: "vim".into(),
                        risk: None,
                        text: Some("x".into()),
                        lost: false,
                    },
                    back,
                    scroll: 0,
                }
            }
            "basket" => a.view = View::Basket { sel: 0 },
            "kinds" => act(a, Do::Kind),
            "help" => key(a, KeyCode::F(1)),
            "small" => a.shrunk(true),
            "typed" => {
                act(a, Do::Follow);
                typ(a, "why");
            }
            "empty" => act(a, Do::Follow),
            _ => {}
        }
    };
    let table: [(&str, &[&str]); 4] = [
        ("draft", &["", "confirm", "refused", "basket", "kinds", "help", "small"]),
        ("answer", &["", "confirm", "refused", "help", "small", "typed", "empty"]),
        ("form", &["", "help", "small"]),
        ("an answer, an older draft", &["", "typed"]),
    ];
    for (under, tops) in table {
        for top in tops {
            for out in ["^C", "killed", "taken"] {
                let at = format!("{top} over {under}, {out}");
                let mut a = app("bash");
                if under == "form" {
                    (a.view, a.reuse) = (View::Reuse { sel: 0, scroll: Some(0) }, Some(edit(&template("mine", "3"))));
                    typ(&mut a, " ");
                } else {
                    if under.ends_with("older draft") {
                        typ(&mut a, "older words");
                    }
                    act(&mut a, Do::Ask);
                    key(&mut a, KeyCode::Char('1'));
                    a.reply(Ok(said.into()));
                    if under == "draft" {
                        act(&mut a, Do::Edit);
                        typ(&mut a, " and שלום");
                    }
                }
                let draft = a.draft.clone();
                boxed(&mut a, top);
                a.hide_taken = out == "taken";
                match out {
                    "killed" => {}
                    _ => ctrl(&mut a, 'c'),
                }
                assert_eq!(a.quit, out != "killed", "{at}");
                let k = Keep::of(&a, "x".into()).unwrap_or_else(|| panic!("{at}: nothing kept"));
                let want = match (under, *top) {
                    ("draft", _) => "words and conversation",
                    ("answer", "typed") => "typed line and conversation",
                    ("answer", _) => "conversation",
                    ("form", _) => "changed template",
                    (_, "typed") => "typed line, words and conversation",
                    _ => "words and conversation",
                };
                // an answer has its own pane with it, and words in the box are for the panel's
                assert_eq!(
                    (k.words.as_str(), k.own),
                    (format!("{want} kept\n").as_str(), under != "answer"),
                    "{at}"
                );
                let whole = if under == "form" { "v3beta" } else { shown };
                assert!(k.text.contains(whole) && k.text.contains(&draft), "{at}: {}", k.text);
                if out == "taken" {
                    assert!(k.body(NOW).is_none(), "{at}");
                    continue;
                }
                let d = dir("work");
                put(&d, &k.body(NOW).expect("kept"));
                let mut b = app("bash");
                b.unhide_in(read_hidden(&d.join("act.state"), "%3", NOW).unwrap(), None);
                assert!(note(&b).unwrap().ends_with(&format!(": {want}")), "{at}: {:?}", note(&b));
                assert_eq!(held(&b).text(), k.text, "{at}");
                if under == "form" {
                    assert!(matches!(b.view, View::Reuse { .. }), "{at}");
                    continue;
                }
                if under == "draft" {
                    assert_eq!((&b.view, &b.draft), (&View::Compose, &draft), "{at}");
                    key(&mut b, KeyCode::Esc);
                } else if matches!(b.view, View::Input { .. }) {
                    key(&mut b, KeyCode::Esc);
                }
                assert!(matches!(b.view, View::Answer { .. }), "{at}: {:?}", b.view);
                // #3238: Esc goes to the box at once, and the answer opens again from there, with its box's
                // words and by a later panel too
                key(&mut b, KeyCode::Esc);
                assert_eq!((&b.view, b.quit), (&View::Compose, false), "{at}");
                assert!(b.puts_by().is_none() && held(&b).names().ends_with("last answer"), "{at}");
                put(&d, &hide_body(&b, NOW).expect("kept"));
                let mut c = app("bash");
                c.unhide_in(read_hidden(&d.join("act.state"), "%3", NOW).unwrap(), None);
                act(&mut c, Do::Reopen);
                assert!(matches!(c.view, View::Answer { .. }), "{at}: {:?}", c.view);
                assert_eq!((&c.run, &c.asides), (&a.run, &b.past.as_ref().unwrap().asides), "{at}");
                act(&mut c, Do::Follow);
                let left = if *top == "typed" { "why" } else { "" };
                assert!(matches!(&c.view, View::Input { text, .. } if text == left), "{at}: {:?}", c.view);
            }
        }
    }
    // #3238: a last answer alone ties no later words to the pane it was for. Its own text goes with that
    // pane, also after a newer panel, and a newer answer takes its place when its text went to the pane
    let ask = |a: &mut App, reply: &str| {
        act(a, Do::Ask);
        key(a, KeyCode::Char('1'));
        a.reply(Ok(reply.into()));
    };
    let next = |a: &App, cmd: &str, now: &str| {
        let k = Keep::of(a, "x".into()).unwrap();
        assert_eq!(k.words, "last answer kept\n");
        let d = dir("alone");
        let p = put(&d, &k.body(NOW).unwrap());
        let mut b = app(cmd);
        b.beside = ["/home/u/proj".into(), now.into()];
        b.unhide_file(&tail(&p), NOW, &p);
        b
    };
    let sends = |a: &mut App| {
        act(a, Do::Put);
        if matches!(a.view, View::Ask { .. }) {
            act(a, Do::Yes);
        }
        let d = dir("from");
        hand_over(a, &d.join("act")).unwrap();
        let read = |x: &str| std::fs::read_to_string(d.join(x)).ok();
        (read("act.cmd").unwrap(), read("act.from"))
    };
    let mut a = app("claude");
    a.beside = ["/home/u/proj".into(), "7:7 old".into()];
    ask(&mut a, "First.<prompt>do one</prompt>");
    key(&mut a, KeyCode::Esc);
    let mut b = next(&next(&a, "bash", "8:8 new"), "bash", "8:8 new");
    // the note of a panel that was closed on the answer says that the pane moved on
    let mut c = app("claude");
    c.beside = a.beside.clone();
    ask(&mut c, "First.<prompt>do one</prompt>");
    let d = dir("moved");
    let p = put(&d, &Keep::of(&c, "x".into()).unwrap().body(NOW).unwrap());
    c = app("vim");
    c.cap.work.dir = "/elsewhere".into();
    c.unhide_file(&tail(&p), NOW, &p);
    assert!(note(&c).unwrap().contains("the pane now runs vim, not claude"), "{:?}", note(&c));
    assert!(note(&c).unwrap().contains(", not /home/u/proj"), "{:?}", note(&c));
    wrote(&mut b, "<prompt>new words</prompt>");
    assert_eq!(sends(&mut b), ("bash\n".into(), None));
    let mut b = next(&a, "bash", "8:8 new");
    act(&mut b, Do::Reopen);
    act(&mut b, Do::Follow);
    typ(&mut b, "why");
    key(&mut b, KeyCode::Enter);
    b.reply(Ok("With no prompt.".into()));
    assert_eq!(sends(&mut b), ("claude\n".into(), Some("7:7 old\n/home/u/proj".into())));
    let mut b = next(&a, "bash", "8:8 new");
    ask(&mut b, "Second.<prompt>do two</prompt>");
    let run = b.run.clone();
    assert_eq!(sends(&mut b), ("bash\n".into(), Some("8:8 new\n/home/u/proj".into())));
    assert_eq!(left(&b).unwrap().past.map(|p| p.run), run);
    // #3355: so it is with a question that Esc left open, once the words of its box are used
    let mut a = app("claude");
    a.beside = ["/home/u/proj".into(), "7:7 old".into()];
    wrote(&mut a, "<question>Which host?</question><option>a</option>");
    key(&mut a, KeyCode::Esc);
    wrote(&mut a, "<prompt>do one</prompt>");
    act(&mut a, Do::Put);
    let used = dir("used");
    a.kept_file = Some(used.join("1:2-3.kept"));
    cockpit_tui::panel::save::open(&used.join("1:2-3.kept"));
    hand_over(&a, &used.join("act")).unwrap();
    assert_eq!(std::fs::read_to_string(used.join("act.words")).unwrap(), "Claude's question kept\n");
    let open = |a: &App, cmd: &str| {
        let d = dir("question");
        let p = put(&d, &left(a).unwrap().body("%3", NOW).unwrap());
        let mut b = app(cmd);
        b.beside = ["/home/u/proj".into(), "8:8 new".into()];
        b.unhide_file(&tail(&p), NOW, &p);
        b
    };
    let mut b = open(&a, "claude");
    let mut c = open(&a, "bash");
    act(&mut b, Do::Question);
    key(&mut b, KeyCode::Char('1'));
    b.reply(Ok("<prompt>do two</prompt>".into()));
    assert_eq!(sends(&mut b), ("claude\n".into(), Some("7:7 old\n/home/u/proj".into())));
    wrote(&mut c, "<prompt>new words</prompt>");
    assert_eq!(sends(&mut c), ("bash\n".into(), None));
    // and with one about the screen, whose answer has a prompt in it
    let mut a = app("claude");
    a.beside = ["/home/u/proj".into(), "7:7 old".into()];
    act(&mut a, Do::Ask);
    key(&mut a, KeyCode::Char('1'));
    a.reply(Ok("<question>Which host?</question><option>a</option>".into()));
    key(&mut a, KeyCode::Esc);
    let mut b = open(&a, "bash");
    act(&mut b, Do::Question);
    key(&mut b, KeyCode::Char('1'));
    b.reply(Ok("It is that one.<prompt>do three</prompt>".into()));
    assert!(matches!(b.view, View::Answer { .. }), "{:?}", b.view);
    assert_eq!(sends(&mut b), ("claude\n".into(), Some("7:7 old\n/home/u/proj".into())));
    // #3010: a line sent from its box is back in it when its call has no answer, and the
    // questions of a write are kept with the answers given
    let asks = "<question>Which host?</question><option>a</option><question>Which port?</question>";
    let made = "<prompt>Fix it\n\nAssumed: the tests stay (they pass)</prompt>";
    for (from, with) in [
        ("explain", vec![]),
        ("follow-up", vec![shown]),
        ("change", vec![]),
        ("answer", vec!["fix the deploy", "Which host?", "host nine", "Which port?"]),
        ("answer after a change", vec!["fix it for all", "Which host?"]),
    ] {
        for out in ["out", "failed", "refused", "cancelled"] {
            // <edit> is a refusal of a write, and an Explain's plain answer
            if out == "refused" && !matches!(from, "change" | "answer" | "answer after a change") {
                continue;
            }
            let at = format!("{from}, its call {out}");
            let mut a = match from {
                "answer" => replied("fix the deploy", asks),
                "change" | "answer after a change" => replied("fix the deploy", made),
                _ => app("bash"),
            };
            match from {
                "answer" => {
                    typ(&mut a, "2host nine");
                    key(&mut a, KeyCode::Enter);
                    typ(&mut a, "1");
                }
                "change" => act(&mut a, Do::Change),
                "answer after a change" => {
                    act(&mut a, Do::Change);
                    typ(&mut a, "fix it for all");
                    key(&mut a, KeyCode::Enter);
                    a.reply(Ok("<question>Which host?</question>".into()));
                    typ(&mut a, "1");
                }
                _ => {
                    act(&mut a, Do::Ask);
                    if from == "follow-up" {
                        key(&mut a, KeyCode::Char('1'));
                        a.reply(Ok(said.into()));
                        act(&mut a, Do::Follow);
                    } else {
                        key(&mut a, KeyCode::Char('5'));
                    }
                }
            }
            assert!(matches!(a.view, View::Input { .. }), "{at}: {:?}", a.view);
            typ(&mut a, "my own words");
            key(&mut a, KeyCode::Enter);
            assert_eq!(a.view, View::Busy, "{at}");
            match out {
                "failed" => a.reply(Err(cockpit_tui::panel::request::Fail::Timeout)),
                "refused" => {
                    a.reply(Ok("<edit path=\"a\">x</edit>".into()));
                    key(&mut a, KeyCode::Esc);
                }
                "cancelled" => key(&mut a, KeyCode::Esc),
                _ => {}
            }
            let k = Keep::of(&a, "x".into()).unwrap_or_else(|| panic!("{at}: nothing kept"));
            let d = dir("sent");
            put(&d, &k.body(NOW).unwrap());
            let mut b = app("bash");
            b.unhide_in(read_hidden(&d.join("act.state"), "%3", NOW).unwrap(), None);
            assert!(
                matches!(&b.view, View::Input { text, .. } if text == "my own words"),
                "{at}: {:?}",
                b.view
            );
            let text = held(&b).text();
            assert_eq!(text, k.text, "{at}");
            assert_eq!(text.matches("my own words").count(), 1, "{at}: {text}");
            assert!(with.iter().all(|w| text.contains(w)), "{at}: {text}");
            // Esc leaves the words in the box, for a panel opened later too
            let View::Input { kind, .. } = b.view else { unreachable!() };
            key(&mut b, KeyCode::Esc);
            put(&d, &hide_body(&b, NOW).unwrap());
            b = app("bash");
            b.unhide_in(read_hidden(&d.join("act.state"), "%3", NOW).unwrap(), None);
            assert_eq!(held(&b).text().matches("my own words").count(), 1, "{at}");
            open_box(&mut b, kind);
            assert!(
                matches!(&b.view, View::Input { text, .. } if text == "my own words") && b.asides.is_empty(),
                "{at}: {:?}",
                b.view
            );
            key(&mut b, KeyCode::Enter);
            assert_eq!(b.view, View::Busy, "{at}: it can be sent again");
            let turns = &b.run.as_ref().unwrap().turns;
            let sent = turns.iter().filter(|t| t.text.contains("my own words")).count();
            assert_eq!(sent, 1, "{at}: and goes out once");
        }
    }
    // #3355: Esc leaves a question open, and the box's button opens the one it was on, with the answers
    // and words given so far and no call, by a later panel too. Its answer closes it
    for hidden in [false, true] {
        let mut a = app("bash");
        asked(&mut a);
        let answer = a.run.clone();
        key(&mut a, KeyCode::Esc);
        wrote(
            &mut a,
            "<question>Which host?</question><option>a</option><question>Which port?</question>",
        );
        key(&mut a, KeyCode::Char('1'));
        open_box(&mut a, InputKind::Other);
        typ(&mut a, "port 80");
        key(&mut a, KeyCode::Esc);
        let (mut run, asides) = (a.run.clone(), a.asides.clone());
        run.as_mut().unwrap().of = Some(a.of());
        [KeyCode::Esc, KeyCode::Esc].map(|k| key(&mut a, k));
        assert_eq!((a.puts_by(), &a.view, asides.len()), (None, &View::Compose, 1), "{hidden}");
        if hidden {
            assert_eq!(held(&a).names(), "typed line, words, last answer and Claude's question");
            let d = dir("open");
            put(&d, &hide_body(&a, NOW).unwrap());
            a = app("bash");
            a.unhide_in(read_hidden(&d.join("act.state"), "%3", NOW).unwrap(), None);
        }
        // the last answer is in More meanwhile, and a question in it leaves the open one alone
        act(&mut a, Do::Reopen);
        assert_eq!(a.run, answer, "{hidden}");
        act(&mut a, Do::Follow);
        typ(&mut a, "why");
        key(&mut a, KeyCode::Enter);
        a.reply(Ok("<question>Which one?</question>".into()));
        [KeyCode::Esc, KeyCode::Esc].map(|k| key(&mut a, k));
        a.pending = false;
        act(&mut a, Do::Question);
        assert!(matches!(a.view, View::Question { .. }) && !a.pending, "{:?}", a.view);
        assert_eq!((&a.run, &a.asides), (&run, &asides), "{hidden}");
        open_box(&mut a, InputKind::Other);
        key(&mut a, KeyCode::Enter);
        a.reply(Ok(made.into()));
        key(&mut a, KeyCode::Esc);
        assert_eq!(a.buttons(&a.view)[2].act, Do::Reopen, "{hidden}");
        assert!(!a.more(&a.view).iter().any(|b| b.act == Do::Reopen), "{hidden}");
    }
    // #3355: a new call's question takes its place, or "You decide" ends them all. What was typed for the old ones is
    // let out, each under its question
    for decide in [false, true] {
        let mut a = replied(
            "fix it",
            "<question>Which host?</question><option>a</option><question>Which port?</question>",
        );
        open_box(&mut a, InputKind::Other);
        typ(&mut a, "my host");
        key(&mut a, KeyCode::Enter);
        open_box(&mut a, InputKind::Other);
        typ(&mut a, "port 80");
        [KeyCode::Esc; 2].map(|k| key(&mut a, k));
        if decide {
            key(&mut a, KeyCode::Char('3'));
            a.reply(Ok(made.into()));
        } else {
            [KeyCode::Esc, KeyCode::Enter].map(|k| key(&mut a, k));
            a.reply(Ok("<question>Which user?</question>".into()));
        }
        assert_eq!(
            a.puts_by().as_deref(),
            Some("Which host?\nmy host\n\nWhich port?\nport 80"),
            "{decide}"
        );
    }
    // a round on a written text that asks first: each way out of its question leads to where the
    // round began, the box with its words or the text, and none to the draft
    for round in [Do::Change, Do::Again] {
        for hidden in [false, true] {
            let at = format!("{round:?}, hidden {hidden}");
            let mut a = replied("fix the deploy", "<question>Which host?</question><option>a</option>");
            key(&mut a, KeyCode::Char('1'));
            a.reply(Ok(made.into()));
            let (text, run) = (a.view.clone(), a.run.clone());
            act(&mut a, round);
            if round == Do::Change {
                typ(&mut a, "my own words");
                key(&mut a, KeyCode::Enter);
            }
            a.reply(Ok("<question>Which branch?</question>".into()));
            assert!(matches!(a.view, View::Question { .. }), "{at}: {:?}", a.view);
            if hidden {
                let d = dir("round");
                put(&d, &hide_body(&a, NOW).unwrap());
                a = app("bash");
                a.unhide_in(read_hidden(&d.join("act.state"), "%3", NOW).unwrap(), None);
            }
            key(&mut a, KeyCode::Esc);
            if round == Do::Change {
                assert!(
                    matches!(&a.view, View::Input { kind: InputKind::Change, text, .. } if text == "my own words"),
                    "{at}: {:?}",
                    a.view
                );
                key(&mut a, KeyCode::Esc);
            }
            assert_eq!((&a.view, &a.run), (&text, &run), "{at}: the text and its conversation as they were");
        }
    }
}

/// #3010: a panel closed with ^C on any screen opens on it again, with all that was typed or paid for,
/// and one that holds nothing keeps nothing. After "Put in pane" only words that were not sent are left.
#[test]
fn a_panel_opens_again_on_the_screen_it_was_closed_on() {
    let d = dir("screens");
    let (shelf, history) = (d.join("templates"), d.join("history"));
    for p in [&shelf, &history] {
        std::fs::create_dir(p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(shelf.join("ask.json"), template("ask", "3")).unwrap();
    let fixed = serde_json::json!({"schema_version": 1, "name": "fixed", "description": "", "body": ["no places"], "vars": []});
    std::fs::write(shelf.join("fixed.json"), fixed.to_string()).unwrap();
    let mut w = replied("the first", "<text>an earlier text</text>");
    (w.history, w.cap.history_keep) = (Some(Ok(history.clone())), Some(String::new()));
    w.reply(Ok("<text>an earlier text</text>".into()));
    assert!(
        !w.keep_written() && std::fs::read_dir(&history).unwrap().count() == 1,
        "{:?}",
        note(&w)
    );
    let many: String = (0..70).map(|i| format!("<step><cmd lang=\"bash\">run {i}</cmd></step>")).collect();
    // a screen, whether a panel there with no words holds something, and what its text has
    let table: [(&str, bool, &[&str]); 19] = [
        ("box", false, &[]),
        ("the questions", false, &[]),
        ("an empty line", false, &[]),
        ("a typed line", true, &["typed here"]),
        ("the saved prompts", false, &[]),
        ("a filled template", true, &["v3xbeta"]),
        ("a template with no places", true, &["no places"]),
        ("a template's changes", true, &["v<<rel>>beta"]),
        ("an earlier text", true, &["an earlier text"]),
        ("an answer", true, &["All fine."]),
        ("a question", true, &["Which host?"]),
        ("a question after Write it again", true, &["Fix it.", "Which host?"]),
        ("a text after an answer", true, &["Fix it.", "Which host?", "You:\na"]),
        ("steps that are all in the pane", false, &[]),
        ("a text", true, &["Fix it."]),
        ("what to change", true, &["typed here"]),
        ("a command", true, &["ls -la"]),
        ("many steps", true, &["run 69"]),
        ("a failed call", true, &["write it"]),
    ];
    let mut sent = 0;
    for (name, holds, has) in table {
        for (older, put_in) in [("", false), ("older words", false), ("", true), ("older words", true)] {
            let at = format!("{name}, {older:?}, put in the pane: {put_in}");
            let fresh = || {
                let mut a = app("bash");
                (a.templates, a.history) = (Some(shelf.clone()), Some(Ok(history.clone())));
                a
            };
            let mut a = fresh();
            // a write goes out from the words in the box
            let asks = ["a question", "a question after Write it again", "a text after an answer"].contains(&name);
            let steps = ["a command", "many steps", "steps that are all in the pane"].contains(&name);
            let writes = asks || steps || ["a text", "what to change", "a failed call"].contains(&name);
            if writes && !older.is_empty() {
                continue;
            }
            typ(&mut a, if writes { "write it" } else { older });
            let from = |a: &mut App, row: Do, nth: usize| {
                act(a, row);
                (0..nth).for_each(|_| key(a, KeyCode::Down));
                key(a, KeyCode::Enter);
            };
            match name {
                "box" => {}
                "the questions" => act(&mut a, Do::Ask),
                "an empty line" | "a typed line" => {
                    act(&mut a, Do::Ask);
                    key(&mut a, KeyCode::Char('5'));
                    typ(&mut a, if name == "a typed line" { "typed here" } else { "" });
                }
                "the saved prompts" => act(&mut a, Do::Saved),
                "a filled template" => {
                    from(&mut a, Do::Saved, 0);
                    typ(&mut a, "x");
                }
                "a template with no places" => from(&mut a, Do::Saved, 1),
                "a template's changes" => {
                    act(&mut a, Do::Saved);
                    act(&mut a, Do::Rework);
                }
                "an earlier text" => {
                    // after the two templates, and Esc leads back to it
                    from(&mut a, Do::Saved, 2);
                    key(&mut a, KeyCode::Esc);
                    assert_eq!((&a.view, &a.entry), (&View::Saved, &None), "{at}");
                    key(&mut a, KeyCode::Enter);
                    assert!(matches!(a.entry, Some((_, _, None))), "{at}: {:?}", a.entry);
                }
                "an answer" => asked(&mut a),
                _ => {
                    key(&mut a, KeyCode::Enter);
                    a.reply(match name {
                        "a failed call" => Err(Fail::Timeout),
                        "a question" | "a text after an answer" => Ok("<question>Which host?</question><option>a</option>".into()),
                        "a command" | "steps that are all in the pane" => Ok("<command lang=\"bash\">ls -la</command>".into()),
                        "many steps" => Ok(format!("<steps>{many}</steps>")),
                        _ => Ok("<prompt>Fix it.</prompt>".into()),
                    });
                    if name == "a question after Write it again" {
                        act(&mut a, Do::Again);
                        a.reply(Ok("<question>Which host?</question>".into()));
                    }
                    if name == "a text after an answer" {
                        key(&mut a, KeyCode::Char('1'));
                        a.reply(Ok("<prompt>Fix it.</prompt>".into()));
                    }
                    // as the panel that comes back after the last one went
                    if let ("steps that are all in the pane", View::Steps { done, .. }) = (name, &mut a.view) {
                        done.fill(true);
                        a.draft.clear();
                    }
                    if name == "what to change" {
                        act(&mut a, Do::Change);
                        typ(&mut a, "typed here");
                    }
                }
            }
            if put_in {
                if a.action.is_none() {
                    if !a.buttons(&a.view).iter().any(|b| b.act == Do::Put) {
                        continue;
                    }
                    act(&mut a, Do::Put);
                }
                if matches!(a.view, View::Ask { .. }) {
                    act(&mut a, Do::Yes);
                }
                assert!(a.action.is_some(), "{at}: {:?}", a.view);
                sent += 1;
                if name == "many steps" {
                    comes_back(&a, &at);
                    continue;
                }
                match older {
                    "" if name == "an answer" => draft_left(&a, ""),
                    "" => assert!(left(&a).is_none(), "{at}"),
                    _ => draft_left(&a, older),
                }
                continue;
            }
            let shown = match &a.view {
                View::Saved | View::Error { .. } => View::Compose,
                View::Reuse { sel, .. } => View::Reuse {
                    sel: *sel,
                    scroll: Some(0),
                },
                v => v.clone(),
            };
            ctrl(&mut a, 'c');
            assert!(a.quit, "{at}");
            let kept = Keep::of(&a, "x".into());
            assert_eq!(kept.is_some(), holds || !older.is_empty(), "{at}");
            let Some(k) = kept else { continue };
            for part in has.iter().copied().chain([a.draft.as_str()]) {
                assert!(k.text.contains(part), "{at}: {part} in {}", k.text);
            }
            let d = dir("screen");
            let p = put(&d, &k.body(NOW).unwrap_or_else(|| panic!("{at}: only its text is kept")));
            let mut b = fresh();
            b.unhide_in(read_hidden(&p, "%3", NOW).unwrap(), None);
            assert_eq!((&b.view, &b.draft, held(&b).text()), (&shown, &a.draft, k.text), "{at}");
            // what a screen shows and `held` does not take is not in the picture
            if shown == a.view {
                (a.note, b.note) = (None, None);
                // the line under a button is there only while it is lit
                for lit in 0..b.buttons(&b.view).len().max(1) {
                    (a.lit, b.lit) = (lit, lit);
                    assert_eq!(screen(&b, 100), screen(&a, 100), "{at}");
                }
            }
            if name == "an earlier text" {
                key(&mut b, KeyCode::Esc);
                assert_eq!(
                    (&b.view, &b.entry),
                    (&View::Saved, &None),
                    "{at}: a template opened next is no text of it"
                );
            }
        }
    }
    // steps of an earlier prompt, with older words in the box: neither takes the place of the other
    let mut a = app("bash");
    typ(&mut a, "older words");
    let step = |cmd: &str| Step {
        cmd: cmd.into(),
        lang: "bash".into(),
        note: String::new(),
    };
    a.view = View::Steps {
        label: "Your commands in steps (bash)".into(),
        items: vec![step("git status"), step("git diff")],
        sel: 0,
        done: vec![false; 2],
    };
    a.entry = Some(("/other".into(), None, Some("other".into())));
    act(&mut a, Do::Put);
    let h = comes_back(&a, "steps of an earlier prompt");
    assert!(h.text().contains("older words") && h.text().contains("git diff"), "{}", h.text());
    assert_eq!(h.entry, a.entry);

    // four screens with and without older words, two texts and three lists of steps
    assert_eq!(sent, 13, "each screen with \"Put in pane\" was sent from");

    // words left in a one-line box with Esc, on each screen that leads to one, and what is sent from there
    type Walk = (&'static str, &'static [InputKind], fn(&mut App));
    let left_in: [Walk; 7] = [
        ("the box", &[InputKind::Explain], |_| {}),
        ("a text, and the box before it", &[InputKind::Explain, InputKind::Change], |a| {
            wrote(a, "<prompt>Fix it.</prompt>")
        }),
        ("steps", &[InputKind::Change], |a| {
            wrote(a, "<command lang=\"bash\">ls -la</command>")
        }),
        ("a question", &[InputKind::Other], |a| {
            wrote(a, "<question>Which host?</question><option>a</option>")
        }),
        ("an answer", &[InputKind::FollowUp], |a| asked(a)),
        ("a draft made from an answer", &[InputKind::FollowUp], |a| asked(a)),
        ("a template with no places", &[InputKind::Explain], |a| {
            act(a, Do::Saved);
            key(a, KeyCode::Down);
            key(a, KeyCode::Enter);
        }),
    ];
    let words = |k: InputKind| format!("left in {k:?}");
    for (name, kinds, go) in left_in {
        for put_in in [false, true] {
            let at = format!("words left on {name}, put in the pane: {put_in}");
            let mut a = app("bash");
            a.templates = Some(shelf.clone());
            for k in kinds {
                // a question about the screen is left in the first box, the others where they are asked
                if *k != InputKind::Explain {
                    go(&mut a);
                }
                open_box(&mut a, *k);
                typ(&mut a, &words(*k));
                key(&mut a, KeyCode::Esc);
                if *k == InputKind::Explain {
                    key(&mut a, KeyCode::Esc);
                }
            }
            if name.starts_with("a template") {
                go(&mut a);
            }
            if name.starts_with("a draft") {
                act(&mut a, Do::Edit);
            }
            let mut on = a.view.clone();
            if let (true, View::Steps { done, .. }) = (put_in, &mut on) {
                done.fill(true);
            }
            let h = if put_in {
                match name {
                    "a question" => continue,
                    "the box" => {
                        typ(&mut a, "as it is");
                        act(&mut a, Do::AsIs);
                    }
                    "a draft made from an answer" => act(&mut a, Do::AsIs),
                    _ => act(&mut a, Do::Put),
                }
                assert!(a.action.is_some(), "{at}: {:?}", a.view);
                if name == "steps" {
                    comes_back(&a, &at);
                }
                left(&a).unwrap_or_else(|| panic!("{at}: the words are lost"))
            } else {
                ctrl(&mut a, 'c');
                held(&a)
            };
            let (d, text) = (dir("left"), h.text());
            for k in kinds {
                assert_eq!(text.matches(&words(*k)).count(), 1, "{at}: {text}");
            }
            // as the next panel reads it
            let p = put(&d, &h.body("%3", NOW).unwrap_or_else(|| panic!("{at}: only its text is kept")));
            for k in kinds {
                let mut b = app("bash");
                b.templates = Some(shelf.clone());
                b.unhide_in(read_hidden(&p, "%3", NOW).unwrap(), None);
                match (put_in, name) {
                    (false, _) => assert_eq!(b.view, on, "{at}"),
                    (_, "a draft made from an answer") => assert!(matches!(b.view, View::Answer { .. }), "{at}: {:?}", b.view),
                    _ if kinds.contains(&InputKind::Change) || name == "an answer" => assert_eq!(b.view, on, "{at}"),
                    _ => assert_eq!((&b.view, b.draft.as_str()), (&View::Compose, ""), "{at}"),
                }
                if *k == InputKind::Explain {
                    while b.view != View::Compose {
                        key(&mut b, KeyCode::Esc);
                    }
                }
                if b.compose_back.is_some() {
                    key(&mut b, KeyCode::Esc);
                }
                open_box(&mut b, *k);
                assert!(
                    matches!(&b.view, View::Input { text, .. } if *text == words(*k)),
                    "{at}: {k:?} leads to {:?}",
                    b.view
                );
            }
        }
    }

    // the ways a box goes with words in it: they leave the panel for a tmux buffer, once
    let next = |a: &mut App| {
        // the second round's question, left for another answer to the first
        a.reply(Ok("<question>Which port?</question><option>a</option>".into()));
        open_box(a, InputKind::Other);
        typ(a, &words(InputKind::Other));
        (0..2).for_each(|_| key(a, KeyCode::Esc));
        assert!(a.gone.is_empty(), "Claude may ask it again");
        key(a, KeyCode::Char('1'));
    };
    type Go = (InputKind, &'static str, fn(&mut App));
    let goes: [Go; 3] = [
        (InputKind::FollowUp, "a newer answer", |a| {
            asked(a);
            open_box(a, InputKind::FollowUp);
            typ(a, "left in FollowUp");
            (0..2).for_each(|_| key(a, KeyCode::Esc));
            asked(a);
            assert!(a.gone.is_empty(), "the last answer is still the older one");
            key(a, KeyCode::Esc);
        }),
        (InputKind::Other, "another question", |a| {
            a.reply(Ok("<question>Which user?</question><option>a</option>".into()))
        }),
        (InputKind::Other, "the text", |a| a.reply(Ok("<prompt>Fix it.</prompt>".into()))),
    ];
    for (kind, name, go) in goes {
        let mut a = app("bash");
        if kind == InputKind::Other {
            wrote(&mut a, "<question>Which host?</question><option>a</option>");
            key(&mut a, KeyCode::Char('1'));
            next(&mut a);
        }
        go(&mut a);
        assert_eq!(a.puts_by(), Some(words(kind)), "{name}");
        // tmux did not take them: the panel holds them, and only the next one tries again
        a.put_by(Err("no answer".into()));
        assert!(a.asides.is_empty() && a.puts_by().is_none(), "{name}");
        let (d, mut b) = (dir("gone"), app("bash"));
        let p = put(&d, &hide_body(&a, NOW).unwrap());
        b.unhide_in(read_hidden(&p, "%3", NOW).unwrap(), None);
        assert_eq!(b.puts_by(), Some(words(kind)), "{name}");
        b.put_by(Ok("its-buffer".into()));
        assert!(!held(&b).text().contains(&words(kind)), "{name}");
        // and no later note takes the place of the one that names the buffer
        if b.view == View::Compose && kind == InputKind::FollowUp {
            typ(&mut b, "x");
            key(&mut b, KeyCode::Enter);
            b.put_by(Ok("its-buffer".into()));
            key(&mut b, KeyCode::Esc);
        }
        assert!(note(&b).is_some_and(|n| n.contains("its-buffer")), "{name}: {:?}", note(&b));
    }
}

/// #2923: a template made in one project is filled in for the pane of another: its folder, the
/// defaults, and what was typed, each put in once and as text, which the history keeps. The answers
/// outlive the panel, on the text they were typed for, and a state no form could have written is refused.
#[test]
fn a_template_is_filled_in_for_another_project() {
    let d = dir("fill");
    std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o700)).unwrap();
    let var = |n: &str, q: &str, v: &str| serde_json::json!({"name": n, "question": q, "default": v, "folder": n == "folder"});
    let t = serde_json::json!({
        "schema_version": 1, "name": "plan", "description": "",
        "body": ["פרוס ", {"var": "what"}, " ב ", {"var": "folder"}, " עם ", {"var": "check"}, {"var": "what"}],
        "vars": [var("folder", "Which folder?", "/old"), var("what", "מה?\u{200f}", "v1"), var("check", "Check?", "make")],
    });
    let file = d.join("plan.json");
    std::fs::write(&file, t.to_string()).unwrap();
    let mut a = app("bash");
    (a.templates, a.cap.work.dir) = (Some(d.to_path_buf()), "/new".into());
    let open = |a: &mut App, row: Do| {
        act(a, row);
        key(a, KeyCode::Enter);
    };
    // a cancelled call leaves its run behind, and the answers come back all the same
    open(&mut a, Do::Ask);
    assert_eq!(a.view, View::Busy);
    key(&mut a, KeyCode::Esc);
    key(&mut a, KeyCode::Esc);
    open(&mut a, Do::Saved);
    key(&mut a, KeyCode::Tab);
    ctrl(&mut a, 'u');
    "<<check>>$(x) גרסה\u{200f}".chars().for_each(|c| key(&mut a, KeyCode::Char(c)));
    let body = json(&hide_body(&a, NOW).unwrap());
    let read = |j: &serde_json::Value| {
        let p = d.join("act.state");
        let _ = std::fs::remove_file(&p);
        put(&d, &format!("cockpit-panel-state 12\n{j}\n"));
        read_hidden(&p, "%3", NOW)
    };
    std::fs::write(&file, "another").unwrap();
    let mut b = app("bash");
    b.templates = Some(d.to_path_buf());
    b.unhide_in(read(&body).unwrap(), None);
    assert!(note(&b).unwrap().contains("changed"), "{:?}", note(&b));
    let filled = "פרוס <<check>>$(x) גרסה ב /new עם make<<check>>$(x) גרסה";
    assert_eq!((&b.view, b.fill.as_ref().unwrap().text().as_str()), (&View::Fill, filled));
    // under the send's question too, the answers are kept
    let lines = Asked::Lines {
        text: "x\ny".into(),
        send: true,
    };
    b.view = View::Ask {
        what: lines,
        back: Box::new(b.view.clone()),
        scroll: 0,
    };
    let kept = held(&b);
    assert!(
        matches!(b.view, View::Ask { .. }) && kept.names() == "filled template",
        "{:?}",
        b.view
    );
    let back = read(&json(&hide_body(&b, NOW).unwrap())).unwrap();
    assert!(back.view == View::Fill && back.fill.is_some());
    key(&mut b, KeyCode::Esc);
    assert_eq!(b.view, View::Fill);
    // an answer longer than a box takes, as a template's own default may be, comes back
    let mut j = body.clone();
    j["fill"]["boxes"]["texts"][1] = serde_json::json!("x".repeat(9000));
    assert!(read(&j).is_ok());
    for (at, odd) in [
        ("/fill/boxes/texts", serde_json::json!([])),
        ("/fill/boxes/at", serde_json::json!(3)),
        ("/fill/template/0/0", serde_json::json!("../plan")),
        ("/fill/template/0/1", serde_json::json!("plan")),
        ("/view", serde_json::json!({"v": "compose"})),
    ] {
        let mut j = body.clone();
        *j.pointer_mut(at).unwrap() = odd;
        assert!(read(&j).is_err(), "{at}");
    }
    // #3010: in Compose the typed answers are an unsent draft, so an edit of the next text asks first
    std::fs::write(&file, t.to_string()).unwrap();
    // #2922: the filled text goes into the history, once for the same answers. A write that failed
    // is tried again, and one whose prune failed is not
    let history = d.join("history");
    std::fs::create_dir(&history).unwrap();
    a.history = Some(Ok(history.clone()));
    a.cap.history_keep = Some("many".into());
    for (mode, says) in [(0o755, true), (0o700, true), (0o700, false)] {
        std::fs::set_permissions(&history, std::fs::Permissions::from_mode(mode)).unwrap();
        act(&mut a, Do::Copy);
        assert_eq!(a.keep_written(), says, "{:?}", note(&a));
    }
    let kept = cockpit_tui::panel::history::list(&history).unwrap();
    let e = kept[0].entry.as_ref().unwrap();
    assert_eq!((kept.len(), e.text.as_str(), e.answers.len()), (1, filled, 3), "{e:?}");
    act(&mut a, Do::Edit);
    assert_eq!((&a.view, a.draft.as_str()), (&View::Compose, filled));
    key(&mut a, KeyCode::Esc);
    open(&mut a, Do::Saved);
    act(&mut a, Do::Edit);
    assert!(
        matches!(a.view, View::Ask { what: Asked::Words, .. }) && a.draft == filled,
        "{:?}",
        a.view
    );
    // while the answers go to the pane, a draft typed in Compose waits for the next panel
    key(&mut a, KeyCode::Esc);
    a.draft = "my own words".into();
    act(&mut a, Do::Put);
    assert_eq!(a.action.as_ref().map(|x| x.text.as_str()), Some("פרוס v1 ב /new עם makev1"));
    draft_left(&a, "my own words");
}

/// #3030: a template is for every project or for one. A global one saved in A, and one from before
/// this, lists and fills in B. One for A only lists in A and its worktree, never in B, a folder of
/// the same last name. Two of one name stay two, also in a form or answers that come back.
/// With the project not known none is saved for it.
#[test]
fn a_template_is_for_every_project_or_for_one() {
    let d = dir("owner");
    let (a, lane, b, t) = (d.join("a/app"), d.join("lane"), d.join("b/app"), d.join("templates"));
    [&a, &b].iter().for_each(|p| std::fs::create_dir_all(p).unwrap());
    let git = |args: &[&str]| {
        let mut c = Command::new("git");
        c.arg("-C")
            .arg(&a)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]);
        c.args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
        assert!(c.output().unwrap().status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&["worktree", "add", "-q", lane.to_str().unwrap()]);
    let pane = |at: &Path| {
        let mut p = app("bash");
        let at = at.to_str().unwrap();
        (p.templates, p.cap.work.dir) = (Some(t.clone()), at.into());
        p.cap.repo = Repo::start(at, "", Duration::from_secs(20));
        p.cap.repo.get();
        p
    };
    let list = |p: &mut App| {
        p.view = View::Compose;
        act(p, Do::Saved);
        listed(p)
    };
    let save = |p: &mut App, name: &str, text: &str, only: bool| {
        // the folder is a place, so the save asks nothing (#3109)
        let here = Here {
            folder: "/w".into(),
            ..Here::default()
        };
        let text = format!("{text} in /w");
        let mut r = Reuse::new(&text, here, p.view.clone(), false).by_hand().unwrap();
        r.pick(&(text.len() - 2..text.len())).unwrap();
        r.close(true).unwrap();
        (p.view, p.reuse) = (View::Name, Some(r));
        typ(p, name);
        if only {
            key(p, KeyCode::Tab);
            key(p, KeyCode::Tab);
            typ(p, " ");
        }
        key(p, KeyCode::Enter);
        p.again().is_none() && p.reuse.is_none()
    };
    let result = |p: &App| match &p.view {
        View::Result { text, .. } => text.clone(),
        View::Fill => p.fill.as_ref().unwrap().text(),
        v => panic!("{v:?}"),
    };
    let mut p = pane(&a);
    assert!(save(&mut p, "plan", "for all", false) && save(&mut p, "plan", "for A", true));
    // a file as every template was before: in the same folder, in the same format
    let old = std::fs::read_to_string(t.join("plan.json")).unwrap().replace("plan", "old");
    std::fs::write(t.join("old.json"), old).unwrap();
    let mut q = pane(&b);
    assert_eq!(list(&mut q), ["old for every project", "plan for every project"]);
    typ(&mut q, "pla");
    assert_eq!(listed(&mut q), ["plan for every project"], "the name is searched");
    ctrl(&mut q, 'u');
    typ(&mut q, "every");
    assert!(listed(&mut q).is_empty(), "whom it is for is not");
    ctrl(&mut q, 'u');
    key(&mut q, KeyCode::Down);
    key(&mut q, KeyCode::Enter);
    assert_eq!(result(&q), format!("for all in {}", b.display()));
    assert!(save(&mut q, "plan", "for B", true));
    let three = ["plan for only app", "old for every project", "plan for every project"];
    for (at, own) in [(&a, "for A"), (&lane, "for A"), (&b, "for B")] {
        let mut p = pane(at);
        assert_eq!(list(&mut p), three, "{at:?}");
        key(&mut p, KeyCode::Enter);
        let back = round(&mut p, "owner-fill");
        assert_eq!(result(&back), format!("{own} in {}", at.display()), "{at:?}");
    }
    // an edit that came back saves over the one it was opened on
    let mut p = pane(&a);
    list(&mut p);
    act(&mut p, Do::Rework);
    act(&mut p, Do::Name);
    key(&mut p, KeyCode::Tab);
    typ(&mut p, "edited");
    let mut back = round(&mut p, "owner-form");
    key(&mut back, KeyCode::Enter);
    let global = std::fs::read_to_string(t.join("plan.json")).unwrap();
    assert!(global.contains("for all") && !global.contains("edited"), "{global}");
    list(&mut p);
    let Some(Item::Template(first)) = p.saved.as_ref().unwrap().selected() else {
        panic!("no template is picked")
    };
    assert_eq!(first.form.as_ref().unwrap().about, "edited");
    // a list that opened before git answered takes the project's in once it has
    let mut p = pane(&lane);
    p.cap.repo = Repo::start(lane.to_str().unwrap(), "", Duration::from_secs(20));
    list(&mut p);
    p.cap.repo.get();
    p.poll();
    assert_eq!((listed(&mut p), p.ticks()), (three.map(String::from).to_vec(), false));
    // git gave no repo for a folder that is in one: nothing is saved under a guess
    let mut p = pane(&lane);
    p.cap.repo = Repo::ready("");
    assert_eq!(list(&mut p), three[1..]);
    assert!(screen(&p, 120).contains("only the ones for every project are here"));
    (p.view, p.reuse) = (View::Name, Some(edit(&template("t", "3"))));
    key(&mut p, KeyCode::Tab);
    key(&mut p, KeyCode::Tab);
    typ(&mut p, " ");
    assert!(note(&p).unwrap().starts_with("still for every project"), "{:?}", note(&p));
    assert_eq!(p.reuse.as_ref().unwrap().owner, Owner::Every);
    // each project has its own private folder
    let all: Vec<_> = std::fs::read_dir(t.join("projects")).unwrap().map(|f| f.unwrap().path()).collect();
    assert_eq!(all.len(), 2);
    for (p, mode) in all.iter().flat_map(|p| [(p.clone(), 0o700), (p.join("plan.json"), 0o600)]) {
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, mode, "{p:?}");
    }
}

/// #3029: a prompt written in one project is in the list in another, with its project, and the search
/// finds it by its window. An entry from before the window was kept still lists, and opens.
#[test]
fn a_prompt_of_another_project_is_listed_and_found_by_its_window() {
    let d = dir("window");
    std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut a = app("bash");
    (a.history, a.cap.history_keep) = (Some(Ok(d.to_path_buf())), Some(String::new()));
    typ(&mut a, "x");
    key(&mut a, KeyCode::Enter);
    a.reply(Ok("<text>the new one</text>".into()));
    assert!(!a.keep_written(), "{:?}", note(&a));
    let new = std::fs::read_dir(&*d).unwrap().next().unwrap().unwrap().path();
    let mut old: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new).unwrap()).unwrap();
    assert_eq!(old.as_object_mut().unwrap().remove("window"), Some("work".into()));
    old["text"] = "the old one".into();
    std::fs::write(d.join("1000000000001-7.json"), old.to_string()).unwrap();

    let mut b = app("bash");
    (b.history, b.cap.work.dir) = (Some(Ok(d.to_path_buf())), "/new".into());
    b.templates = Some(d.join("templates"));
    act(&mut b, Do::Saved);
    let row = |s: &str, text: &str| s.lines().find(|l| l.contains(text)).map(String::from).unwrap_or_default();
    for w in [120, 44] {
        let all = screen(&b, w);
        assert!(
            row(&all, "the new one").contains("proj") && row(&all, "the old one").contains("proj"),
            "{all}"
        );
    }
    // only the entry that kept its window is found by it, and "What you asked" names both
    typ(&mut b, "work");
    let found = screen(&b, 120);
    assert!(found.contains("the new one") && !found.contains("the old one"), "{found}");
    act(&mut b, Do::Asked);
    let whole = screen(&b, 120);
    assert!(whole.contains("proj, work, ") && whole.contains("the new one"), "{whole}");
    key(&mut b, KeyCode::Esc);
    ctrl(&mut b, 'u');
    key(&mut b, KeyCode::Down);
    key(&mut b, KeyCode::Enter);
    assert!(
        matches!(&b.view, View::Result { text, .. } if text == "the old one"),
        "{:?}",
        b.view
    );
    assert!(screen(&b, 120).contains(" from proj, for "), "{}", screen(&b, 120));
    // its way back is the list
    key(&mut b, KeyCode::Esc);
    assert_eq!(b.view, View::Saved);
}

/// #3251: `^U` deleted only what was before the cursor, and nothing brought it back.
#[test]
fn a_cleared_box_is_empty_and_comes_back() {
    let mut a = app("claude");
    let words = "fix the cart @src/cart.rs:4 שלום 👩‍💻\n".repeat(200);
    a.paste(&words);
    let whole = a.draft.clone();
    assert!(whole.chars().count() > 7000);
    a.cur = whole.len() / 2;
    ctrl(&mut a, 'u');
    assert_eq!((a.draft.as_str(), a.cur), ("", 0));
    assert!(note(&a).unwrap().contains("^Z"), "{:?}", note(&a));
    // what is typed since stays, and a second clear loses none of the first
    typ(&mut a, "second");
    ctrl(&mut a, 'u');
    ctrl(&mut a, 'z');
    assert_eq!(a.draft, "second");
    ctrl(&mut a, 'u');
    ctrl(&mut a, 'u');
    typ(&mut a, "new ");
    ctrl(&mut a, 'z');
    assert_eq!(a.draft, "new second");
    ctrl(&mut a, 'z');
    assert_eq!(a.draft, format!("new second{whole}"));
    ctrl(&mut a, 'z');
    assert_eq!(a.draft, format!("new second{whole}"), "each comes back once");
    // no room for all of it: it is kept, and none of it is cut off
    ctrl(&mut a, 'u');
    typ(&mut a, &"x".repeat(1500));
    ctrl(&mut a, 'z');
    assert_eq!(a.draft, "x".repeat(1500));
    (0..1500).for_each(|_| key(&mut a, KeyCode::Backspace));
    ctrl(&mut a, 'z');
    assert_eq!(a.draft, format!("new second{whole}"));
    // a kind picked since the clear stays
    ctrl(&mut a, 'u');
    a.out = OutType::Command;
    ctrl(&mut a, 'z');
    assert_eq!(a.out, OutType::Command);
    // another box has none of it
    ctrl(&mut a, 'u');
    a.view = View::Input {
        kind: InputKind::Explain,
        text: "why".into(),
        cur: 0,
        back: Box::new(View::Compose),
    };
    ctrl(&mut a, 'z');
    ctrl(&mut a, 'u');
    ctrl(&mut a, 'z');
    ctrl(&mut a, 'z');
    let View::Input { text, .. } = &a.view else {
        panic!("{:?}", a.view)
    };
    assert_eq!(text, "why");
    a.view = View::Compose;
    ctrl(&mut a, 'z');
    assert_eq!(a.draft, format!("new second{whole}"));
}

/// A key that comes `at` this ms, alone or as part of a burst, on a screen that was drawn.
fn came(a: &mut App, code: KeyCode, at: &mut u64, how: Came) {
    screen(a, 97);
    a.frame(*at);
    *at += 1000;
    a.wait.no_input(*at, false);
    a.key_at(KeyEvent::from(code), *at, how);
}

/// The rows that `/` has under the box, the one that puts the line in the pane as "as is".
fn names(a: &App) -> Option<Vec<&'static str>> {
    let name = |r: &Row| if let Row::Command(c) = r { c.name } else { "as is" };
    a.commands().map(|(_, all)| all.iter().map(name).collect())
}

/// #3310: `/` in the empty box lists the commands. None starts a paid write, no words are lost, and what
/// only looked for a command is not kept as text.
#[test]
fn a_command_line_opens_its_list_and_never_a_paid_write() {
    let mut at = 1000;
    let typed = |a: &mut App, at: &mut u64, s: &str| s.chars().for_each(|c| came(a, KeyCode::Char(c), at, Came::Alone));

    let mut a = app("claude");
    typed(&mut a, &mut at, "/");
    assert_eq!(
        names(&a).unwrap(),
        ["/explain", "/templates", "/last", "/doing", "/waiting", "/history"]
    );
    typed(&mut a, &mut at, "te");
    assert_eq!(names(&a).unwrap(), ["/templates"]);
    assert_eq!(held(&a).draft, "", "half a command is no text to keep");
    came(&mut a, KeyCode::Esc, &mut at, Came::Alone);
    assert_eq!((a.draft.as_str(), a.view == View::Compose, a.quit), ("", true, false));
    ctrl(&mut a, 'z');
    assert_eq!((a.draft.as_str(), names(&a)), ("/te", None));

    // pasted, with a mark or none, it is text, and Enter opens the list, not a write
    for marked in [true, false] {
        let mut a = app("claude");
        match marked {
            true => a.paste("/templates are broken"),
            false => "/templates are broken"
                .chars()
                .for_each(|c| came(&mut a, KeyCode::Char(c), &mut at, Came::After)),
        }
        assert_eq!(names(&a), None);
        came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
        assert_eq!((names(&a).unwrap(), a.pending), (vec!["/templates", "as is"], false));
        assert_eq!(held(&a).draft, "/templates are broken");
        came(&mut a, KeyCode::Enter, &mut at, Came::After);
        assert!(
            names(&a).is_some() && a.draft == "/templates are broken",
            "an Enter of a burst does nothing"
        );
        // the command opens, and the words are there again after it
        came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
        assert_eq!(a.view, View::Saved);
        came(&mut a, KeyCode::Esc, &mut at, Came::Alone);
        assert_eq!((a.draft.as_str(), names(&a)), ("/templates are broken", None));
        // the other button writes them
        came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
        came(&mut a, KeyCode::Tab, &mut at, Came::Alone);
        came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
        assert!(a.pending && a.view == View::Busy, "{:?}", a.view);
    }

    // the start of one counts too, and alone it is not kept, also with no list open
    for text in ["/te", "/templates", "/te "] {
        let mut a = app("claude");
        a.paste(text);
        assert_eq!((names(&a), held(&a).draft.as_str()), (None, ""), "{text}");
        came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
        assert_eq!((names(&a).unwrap()[0], a.pending), ("/templates", false), "{text}");
    }

    // the box over an answer has them too, and the answer can be opened again
    let mut a = app("claude");
    act(&mut a, Do::Ask);
    key(&mut a, KeyCode::Char('1'));
    a.reply(Ok("The cart asks once for each item.".into()));
    act(&mut a, Do::Edit);
    ctrl(&mut a, 'u');
    a.paste("/templates");
    came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
    assert_eq!((names(&a), &a.view), (Some(vec!["/templates", "as is"]), &View::Compose));
    came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
    came(&mut a, KeyCode::Esc, &mut at, Came::Alone);
    act(&mut a, Do::Reopen);
    assert!(matches!(a.view, View::Answer { .. }), "{:?}", a.view);

    // what the agent does leads back to the box for free, and a pane with no agent has no such command
    let mut a = app("claude");
    typed(&mut a, &mut at, "/doing");
    came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
    assert_eq!((&a.view, a.draft.as_str()), (&View::Doing, ""));
    came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
    assert_eq!((&a.view, a.lists(), a.pending), (&View::Compose, false, false));
    let mut a = app("bash");
    typed(&mut a, &mut at, "/doing");
    assert_eq!(names(&a), None);

    // who needs you is free too, and with nobody read yet its Enter leads back to the box
    let mut a = app("claude");
    typed(&mut a, &mut at, "/waiting");
    came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
    assert!(matches!(a.view, View::Waiting { .. }) && a.draft.is_empty(), "{:?}", a.view);
    came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
    assert_eq!((&a.view, a.pending, a.quit), (&View::Compose, false, false));

    // a path and a line with a blank before it are text
    for text in ["/home/x/a.rs crashes", " /explain"] {
        let mut a = app("claude");
        typed(&mut a, &mut at, text);
        assert_eq!(names(&a), None, "{text}");
        came(&mut a, KeyCode::Enter, &mut at, Came::Alone);
        assert!(a.pending, "{text}");
    }
}

/// #3311: a command of Claude's goes in its box as it was typed and is not sent. `/last` and `/history` open what the
/// saved prompts have, and lead back to the line in the box.
#[test]
fn a_command_of_claudes_goes_as_it_is_and_an_earlier_prompt_leads_back() {
    let mut at = 1000;
    let enter = |a: &mut App, at: &mut u64| came(a, KeyCode::Enter, at, Came::Alone);
    for (text, rows) in [
        ("/review the  last commit ", vec!["as is"]),
        ("/explain", vec!["/explain", "as is"]),
    ] {
        let mut a = app("claude");
        a.paste(text);
        enter(&mut a, &mut at);
        assert_eq!((names(&a).unwrap(), a.pending), (rows.clone(), false), "{text}");
        (1..rows.len()).for_each(|_| came(&mut a, KeyCode::Down, &mut at, Came::Alone));
        enter(&mut a, &mut at);
        let went = a.action.as_ref().map(|x| (x.verb, x.text.as_str()));
        assert_eq!(went, Some(("paste", text)));
    }
    let mut a = app("bash");
    a.paste("/review it");
    enter(&mut a, &mut at);
    assert!(a.pending, "on a shell it is text");

    let d = Scratch::fresh(std::env::temp_dir().join(format!("cockpit-history-{}", std::process::id())));
    std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o700)).unwrap();
    let entries = [
        ("/home/u/proj", "write", "the cart is slow"),
        ("/home/u/proj", "explain", "look at the cart"),
        ("/home/u/other", "write", "the cart of another project"),
    ];
    for (i, (dir, flow, text)) in entries.iter().enumerate() {
        let e = serde_json::json!({"schema_version": 1, "dir": dir, "window": "w", "flow": flow, "request": "r",
            "answers": [], "label": "Your prompt", "text": text, "steps": null});
        std::fs::write(d.join(format!("180000000000{i}-7.json")), e.to_string()).unwrap();
    }
    let text = |a: &App| match &a.view {
        View::Result { text, .. } => text.clone(),
        v => panic!("{v:?}"),
    };
    let mut a = app("claude");
    a.history = Some(Ok(d.to_path_buf()));
    a.paste("/last");
    enter(&mut a, &mut at);
    enter(&mut a, &mut at);
    assert_eq!(text(&a), "the cart is slow");
    came(&mut a, KeyCode::Esc, &mut at, Came::Alone);
    assert_eq!((&a.view, a.draft.as_str(), a.lists()), (&View::Compose, "", false));

    a.paste("/history cart");
    enter(&mut a, &mut at);
    assert_eq!((a.found.as_ref().unwrap().found().len(), names(&a)), (3, None));
    "slow".chars().for_each(|c| came(&mut a, KeyCode::Char(c), &mut at, Came::Alone));
    assert!(a.found.as_ref().unwrap().found().is_empty());
    enter(&mut a, &mut at);
    assert!(a.lists() && !a.pending, "with nothing found Enter does nothing");
    (0..4).for_each(|_| came(&mut a, KeyCode::Backspace, &mut at, Came::Alone));
    came(&mut a, KeyCode::Down, &mut at, Came::Alone);
    enter(&mut a, &mut at);
    assert_eq!(text(&a), "the cart is slow");
    came(&mut a, KeyCode::Esc, &mut at, Came::Alone);
    assert_eq!((a.draft.as_str(), a.lists(), a.pending), ("/history cart", true, false));
    // once what it found is used, the line is done with
    enter(&mut a, &mut at);
    act(&mut a, Do::Put);
    assert_eq!((a.action.is_some(), left(&a).map(|h| h.draft)), (true, None));
}
