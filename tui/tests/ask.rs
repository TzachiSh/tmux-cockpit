//! The board's answer to an agent's question (#1507): the keys that give it, its send and the hook's wait over one
//! store, with a transcript the test writes in Claude Code's place. And that its letters never are keys of the board.
mod fake;

use cockpit_tui::ask::answer::{Open, Refused, Reply, Wait, answers, open, put};
use cockpit_tui::ask::model;
use cockpit_tui::ask::popup::{Popup, Step};
use cockpit_tui::store::{Key, LocalStore, Store};
use cockpit_tui::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

#[test]
fn a_board_answer_reaches_its_own_ask_and_a_stale_one_does_not() {
    let d = std::env::temp_dir().join(format!("ask-answer-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let held = fake::env_lock();
    // SAFETY: each test of this program holds the lock from before its first other thread to its end
    unsafe { fake::set_var(&held, "XDG_STATE_HOME", &d) };
    let root = d.join("tmux-cockpit/store");
    let file = d.join("11111111-2222-4333-8444-555555555555.jsonl");
    let row = |kind: &str, block: Value| {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&file).unwrap();
        let r = json!({"type": kind, "timestamp": "2026-01-01T00:00:00.000Z", "message": {"content": [block]}});
        writeln!(f, "{r}").unwrap();
    };
    let input = json!({"questions": [
        {"question": "Which colour?", "header": "Colour", "options": [{"label": "Red", "description": ""}, {"label": "$(id)", "description": ""}]},
        {"question": "Which fruits?", "header": "Fruit", "multiSelect": true, "options": [{"label": "Apple", "description": ""}, {"label": "Pear", "description": ""}, {"label": "Plum", "description": ""}]},
    ]});
    let ask = |id: &str| {
        row(
            "assistant",
            json!({"type": "tool_use", "id": id, "name": "AskUserQuestion", "input": input}),
        )
    };
    let reply = |picks: &[usize], own: &str| Reply {
        picks: picks.to_vec(),
        own: own.into(),
        ..Reply::default()
    };
    let replies = [reply(&[], " $(id) "), reply(&[0, 2], "Fig")];
    let store = LocalStore::new(&root).unwrap();
    // an equal ask, answered before
    ask("toolu_old");
    row("user", json!({"type": "tool_result", "tool_use_id": "toolu_old"}));
    ask("toolu_new");
    assert_eq!(
        put(&store, &file, "toolu_new", &replies),
        Err(Refused::TooLate),
        "no hook waits yet"
    );

    let wait = Wait {
        store: root,
        // looked at only after 5 s
        pane: "%none".into(),
        session: "11111111222243338444555555555555".into(),
        transcript: file.clone(),
        ask: model::parse("", &input).unwrap(),
        input: input.clone(),
    };
    let hook = std::thread::spawn(move || wait.run());
    let end = Instant::now() + Duration::from_secs(10);
    while open(&store, &file, "toolu_new") != Open::Yes {
        assert!(Instant::now() < end, "the hook never named its ask");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        put(&store, &file, "toolu_old", &replies),
        Err(Refused::MovedOn),
        "the older ask is closed"
    );
    let th = Theme::fixed();
    let asks = model::parse("toolu_new", &input).unwrap();
    let mut window = Popup::open(asks, "%none", "Lead", Some(file.clone()), None);
    window.on = true;
    // typed and picked, and no Enter by habit answers: no question has an answer lit before a key goes to one
    for k in "\n\n$(id)\n\n 13Fig\n".chars() {
        let code = if k == '\n' { KeyCode::Enter } else { KeyCode::Char(k) };
        let step = window.key(&th, code.into(), Rect::new(0, 0, 97, 48), None);
        assert!(matches!(step, Step::Chose | Step::Next | Step::Stay), "{k:?}: {step:?}");
    }
    let said = hook.join().unwrap().unwrap().expect("a decision");
    let d1 = &said["hookSpecificOutput"]["decision"];
    assert_eq!(d1["behavior"], "allow");
    assert_eq!(d1["updatedInput"]["questions"], input["questions"]);
    assert_eq!(
        d1["updatedInput"]["answers"],
        json!({"Which colour?": "$(id)", "Which fruits?": "Apple, Plum, Fig"})
    );
    assert_eq!(open(&store, &file, "toolu_new"), Open::Over, "the hook ended its wait");
    let left = store.get(&Key::new("ask.11111111222243338444555555555555").unwrap()).unwrap().0;
    assert_eq!(left["replies"], json!([]), "own words stay in the store");

    // a finished plan (#3467): its yeses are the ones in its window, and none while an agent's text stands there in its place
    let window = " Would you like to proceed?\n\n ❯ 1. Yes, and use auto mode\n   2. Yes, manually approve edits\n   3. Tell Claude what to change\n      shift+tab to approve with this feedback\n\n ctrl+g to edit in Vim · p.md · esc to cancel\n";
    let labels = |plan: &str, screen: &str| model::offered(plan, screen).into_iter().map(|o| o.label).collect::<Vec<_>>();
    let both = ["Yes, and use auto mode", "Yes, manually approve edits"];
    assert_eq!(labels("Paint", &format!("{window}─── shop ─\n\n")), both);
    for over in [
        "  Showing detailed transcript",
        " Which?\n ❯ 1. Red\n Enter to select · esc to cancel",
    ] {
        assert!(labels("Paint", &format!("{window}\n{over}\n")).is_empty(), "{over}");
    }
    assert!(labels(&format!("# Would **you** like to\nproceed?\n{window}"), window).is_empty());

    // a yes carries the mode of the words that the person saw, a no their own words, and a plan
    // that came after the one they saw gets neither
    let yes = |words: &str| Reply {
        yes: words.into(),
        ..Reply::default()
    };
    let modes = [
        (yes("Yes, and use auto mode"), Some("auto")),
        (yes("Yes, auto-accept edits"), Some("acceptEdits")),
        (yes("Yes, manually approve edits"), Some("default")),
        (reply(&[], " keep $(id) "), None),
    ];
    for (n, (said, mode)) in modes.into_iter().enumerate() {
        let input = json!({"plan": format!("# Plan {n}\n\n$(id) #(id)"), "planFilePath": "/p.md"});
        let id = format!("toolu_plan{n}");
        row(
            "assistant",
            json!({"type": "tool_use", "id": id, "name": "ExitPlanMode", "input": input}),
        );
        let wait = Wait {
            store: d.join("tmux-cockpit/store"),
            pane: "%none".into(),
            session: "11111111222243338444555555555555".into(),
            transcript: file.clone(),
            ask: model::read("ExitPlanMode", "", &input).unwrap(),
            input: input.clone(),
        };
        let none = answers(&wait.ask, &[yes("Yes, and switch to BYPASS PERMISSIONS")]);
        assert_eq!(none, None, "a yes that the board does not give");
        let hook = std::thread::spawn(move || wait.run());
        let end = Instant::now() + Duration::from_secs(10);
        while open(&store, &file, &id) != Open::Yes {
            assert!(Instant::now() < end, "the hook never named its plan");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(put(&store, &file, "toolu_new", std::slice::from_ref(&said)), Err(Refused::MovedOn));
        put(&store, &file, &id, &[said]).unwrap();
        let told = hook.join().unwrap().unwrap().expect("a decision");
        let d1 = &told["hookSpecificOutput"]["decision"];
        match mode {
            Some(mode) => {
                assert_eq!((&d1["behavior"], &d1["updatedInput"]), (&json!("allow"), &input));
                let to = json!([{"type": "setMode", "mode": mode, "destination": "session"}]);
                assert_eq!(d1["updatedPermissions"], to);
            }
            None => assert_eq!(*d1, json!({"behavior": "deny", "message": "keep $(id)"})),
        }
        row("user", json!({"type": "tool_result", "tool_use_id": id}));
    }
    std::fs::remove_dir_all(&d).unwrap();
}

/// The pane answers while a person types on the board. The rest of the word must not reach the board, where `x` and then
/// `y` kill the agent.
#[test]
fn a_question_that_ends_under_the_typing_keeps_the_keys_until_esc() {
    let d = std::env::temp_dir().join(format!("ask-ends-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let held = fake::env_lock();
    // SAFETY: each test of this program holds the lock from before its first other thread to its end
    unsafe { fake::set_var(&held, "XDG_STATE_HOME", &d) };
    let (root, file) = (d.join("tmux-cockpit/store"), d.join("11111111-2222-4333-8444-555555555555.jsonl"));
    let row = |kind: &str, block: Value| {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&file).unwrap();
        writeln!(f, "{}", json!({"type": kind, "message": {"content": [block]}})).unwrap();
    };
    let input = json!({"questions": [{"question": "Which?", "header": "One", "options": [{"label": "A", "description": ""}, {"label": "B", "description": ""}]}]});
    row(
        "assistant",
        json!({"type": "tool_use", "id": "toolu_one", "name": "AskUserQuestion", "input": input}),
    );
    let wait = Wait {
        store: root.clone(),
        pane: "%none".into(),
        session: "11111111222243338444555555555555".into(),
        transcript: file.clone(),
        ask: model::parse("", &input).unwrap(),
        input: input.clone(),
    };
    let hook = std::thread::spawn(move || wait.run());
    let store = LocalStore::new(&root).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while open(&store, &file, "toolu_one") != Open::Yes {
        assert!(Instant::now() < end, "the hook never named its ask");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (th, area) = (Theme::fixed(), Rect::new(0, 0, 97, 48));
    let asks = model::parse("toolu_one", &input).unwrap();
    let mut window = Popup::open(asks.clone(), "%none", "Lead", Some(file.clone()), None);
    window.on = true;
    assert_eq!(window.key(&th, KeyCode::Char('e').into(), area, None), Step::Chose);
    row("user", json!({"type": "tool_result", "tool_use_id": "toolu_one"}));
    assert_eq!(hook.join().unwrap().unwrap(), None, "the pane decides");

    // first the hook alone has ended, then the board read that the question did
    for (word, ends) in [("xplicitly", false), ("q?ijk y", true)] {
        match ends {
            true => assert_eq!(window.over(None, true), None, "it closed under the typing"),
            false => assert_eq!(window.over(Some(&asks), true), None),
        }
        for c in word.chars() {
            let step = window.key(&th, KeyCode::Char(c).into(), area, None);
            assert!(matches!(step, Step::Chose | Step::Stay), "{c}: {step:?}");
        }
        // another line may follow, so it opens no pane and does not leave
        assert_eq!(window.key(&th, KeyCode::Enter.into(), area, None), Step::Chose);
        // the risks cover the words
        for code in [KeyCode::F(2), KeyCode::Enter, KeyCode::F(2)] {
            assert_eq!(window.key(&th, code.into(), area, None), Step::Stay);
        }
        // with the last letter gone Enter does what it does without words
        let mut emptied = window.clone();
        for _ in 0..40 {
            emptied.key(&th, KeyCode::Backspace.into(), area, None);
        }
        let leaves = if ends { Step::Close } else { Step::Jump };
        assert_eq!(emptied.key(&th, KeyCode::Enter.into(), area, None), leaves);
    }
    let mut drawn = ratatui::Terminal::new(ratatui::backend::TestBackend::new(97, 48)).unwrap();
    drawn.draw(|f| drop(window.render(f, area, &th))).unwrap();
    let drawn = drawn.backend().to_string();
    assert!(
        drawn.contains("explicitly") && drawn.contains("q?ijk y"),
        "a letter is gone: {drawn}"
    );
    assert_eq!(window.key(&th, KeyCode::Esc.into(), area, None), Step::Close);

    // an Enter that was meant for a new line sends, and the person types on, over the send and the end
    let input = json!({"questions": [{"question": "And then?", "header": "Two", "options": [{"label": "A", "description": ""}, {"label": "B", "description": ""}]}]});
    row(
        "assistant",
        json!({"type": "tool_use", "id": "toolu_two", "name": "AskUserQuestion", "input": input}),
    );
    let wait = Wait {
        store: root.clone(),
        pane: "%none".into(),
        session: "11111111222243338444555555555555".into(),
        transcript: file.clone(),
        ask: model::parse("", &input).unwrap(),
        input: input.clone(),
    };
    let hook = std::thread::spawn(move || wait.run());
    let end = Instant::now() + Duration::from_secs(10);
    while open(&store, &file, "toolu_two") != Open::Yes {
        assert!(Instant::now() < end, "the hook never named its ask");
        std::thread::sleep(Duration::from_millis(20));
    }
    let asks = model::parse("toolu_two", &input).unwrap();
    let mut window = Popup::open(asks, "%none", "Lead", Some(file.clone()), None);
    window.on = true;
    let types = |window: &mut Popup, word: &str| {
        for c in word.chars() {
            let step = window.key(&th, KeyCode::Char(c).into(), area, None);
            assert!(matches!(step, Step::Chose | Step::Stay), "{c}: {step:?}");
        }
    };
    types(&mut window, "first");
    assert_eq!(window.key(&th, KeyCode::Enter.into(), area, None), Step::Next);
    types(&mut window, "expl");
    let said = hook.join().unwrap().unwrap().expect("the answer went out");
    assert_eq!(
        said["hookSpecificOutput"]["decision"]["updatedInput"]["answers"],
        json!({"And then?": "first"})
    );
    let mut f = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
    let result = json!({"type": "tool_result", "tool_use_id": "toolu_two"});
    writeln!(
        f,
        "{}",
        json!({"type": "user", "message": {"content": [result]}, "toolUseResult": {"answers": {"And then?": "first"}}})
    )
    .unwrap();
    assert_eq!(window.over(None, true), None, "it closed under the typing");
    types(&mut window, "icitly");
    let mut drawn = ratatui::Terminal::new(ratatui::backend::TestBackend::new(97, 48)).unwrap();
    drawn.draw(|f| drop(window.render(f, area, &th))).unwrap();
    let drawn = drawn.backend().to_string();
    assert!(
        drawn.contains("explicitly") && !drawn.contains("first") && drawn.contains("Lead has your answer. This is not sent"),
        "{drawn}"
    );
    assert_eq!(window.key(&th, KeyCode::Enter.into(), area, None), Step::Chose);
    for _ in 0.."explicitly\n".len() {
        window.key(&th, KeyCode::Backspace.into(), area, None);
    }
    let left = window.key(&th, KeyCode::Enter.into(), area, None);
    assert_eq!(left, Step::Close, "an empty field keeps Enter as the way back");
    std::fs::remove_dir_all(&d).unwrap();
}
