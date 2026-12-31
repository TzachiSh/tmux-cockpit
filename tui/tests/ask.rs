//! The board's answer to an agent's question (#1507): the board's send and the hook's wait over one
//! store, with a transcript the test writes in Claude Code's place.
use cockpit_tui::ask::answer::{Open, Refused, Reply, Wait, open, put};
use cockpit_tui::ask::model;
use cockpit_tui::store::LocalStore;
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

#[test]
fn a_board_answer_reaches_its_own_ask_and_a_stale_one_does_not() {
    let d = std::env::temp_dir().join(format!("ask-answer-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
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
    };
    let replies = [reply(&[], " $(id) "), reply(&[0, 2], "Fig")];
    let store = LocalStore::new(d.join("store")).unwrap();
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
        store: d.join("store"),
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
    put(&store, &file, "toolu_new", &replies).unwrap();
    let said = hook.join().unwrap().unwrap().expect("a decision");
    let d1 = &said["hookSpecificOutput"]["decision"];
    assert_eq!(d1["behavior"], "allow");
    assert_eq!(d1["updatedInput"]["questions"], input["questions"]);
    assert_eq!(
        d1["updatedInput"]["answers"],
        json!({"Which colour?": "$(id)", "Which fruits?": "Apple, Plum, Fig"})
    );
    assert_eq!(open(&store, &file, "toolu_new"), Open::Over, "the hook ended its wait");
    std::fs::remove_dir_all(&d).unwrap();
}
