//! The pure halves of the panel: redaction, the envelope, routing, examples and
//! the session sniff. No test here sets a variable of its own; panel_env.rs
//! does. The binary takes one fixed environment instead (#957).

use cockpit_tui::panel::redact::{redact, redact_rows};

fn hid(s: &str) -> String {
    redact(s).0
}

#[test]
fn a_private_key_block_goes_whole_even_when_cut_off() {
    let pem = "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIx\nabc\n-----END RSA PRIVATE KEY-----\nb";
    assert_eq!(redact(pem), ("a\n[hidden]\nb".into(), 1));
    assert_eq!(hid("x -----BEGIN PRIVATE KEY-----\nMIIx"), "x [hidden]");
    assert_eq!(hid("-----BEGIN PUBLIC KEY-----\nMIIx"), "-----BEGIN PUBLIC KEY-----\nMIIx");
}

#[test]
fn each_token_shape_is_hidden() {
    let cases = [
        ("k sk-ant-api03-abcdefghij end", "k [hidden] end"),
        ("sk-abcdefghijklmnopqrst1", "[hidden]"),
        (r#"{\"k\":\"sk-my-local-master-key-please\"}"#, r#"{\"k\":\"[hidden]\"}"#),
        ("ghp_abcdefghijABCDEFGHIJ12", "[hidden]"),
        ("gho_abcdefghijABCDEFGHIJ12", "[hidden]"),
        ("ghu_abcdefghijABCDEFGHIJ12", "[hidden]"),
        ("ghs_abcdefghijABCDEFGHIJ12", "[hidden]"),
        ("ghr_abcdefghijABCDEFGHIJ12", "[hidden]"),
        ("github_pat_11AAAAAAA_bbbbbbbbbbbbbbbb", "[hidden]"),
        ("id AKIAABCDEFGHIJKLMNOP.", "id [hidden]."),
        ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abcd", "[hidden]"),
        ("xoxb-1234567890-abc", "[hidden]"),
        ("xoxa-1234567890-abc", "[hidden]"),
        ("xoxp-1234567890-abc", "[hidden]"),
        ("xoxr-1234567890-abc", "[hidden]"),
        ("xoxs-1234567890-abc", "[hidden]"),
        ("abcdefghij-abcdefghijklmnopqrstu1", "[hidden]"),
    ];
    for (input, want) in cases {
        assert_eq!(redact(input), (want.to_string(), 1), "{input}");
    }
    // a password that only its place tells: the name and the host stay
    for (text, want) in [
        ("curl -u dana:pw-x1 https://x.dev", "curl -u dana:[hidden] https://x.dev"),
        ("curl -sSu dana:pw-x1 x.dev", "curl -sSu dana:[hidden] x.dev"),
        ("curl -s \\\n  -udana:pw-x1 x.dev", "curl -s \\\n  -udana:[hidden] x.dev"),
        ("curl -U dana:12 x.dev", "curl -U dana:[hidden] x.dev"),
        ("--user dana:pw-x1 x", "--user dana:[hidden] x"),
        ("--user=dana:pw-x1 x", "--user=dana:[hidden] x"),
        ("--proxy-user 'dana:pw x1' x", "--proxy-user 'dana:[hidden]' x"),
        ("curl -u dana:\"pw x1\" x", "curl -u dana:\"[hidden]\" x"),
        ("docker run img/curl:8.5 -u 10:20 x", "docker run img/curl:8.5 -u 10:[hidden] x"),
        (
            "curl https://x.dev/docker -u dana:dana",
            "curl https://x.dev/docker -u dana:[hidden]",
        ),
        ("docker run img tool --user dana:pw-x1", "docker run img tool --user dana:[hidden]"),
        ("http -a dana:pw-x1 x.dev", "http -a dana:[hidden] x.dev"),
        ("https://dana:pw-x1@x.dev:80/a", "https://dana:[hidden]@x.dev:80/a"),
        ("git+https://dana:p%40w@x.dev/a", "git+https://dana:[hidden]@x.dev/a"),
        ("https://dana:p/w@x.dev/a", "https://dana:[hidden]@x.dev/a"),
        ("redis://:pw@x:6379/0", "redis://:[hidden]@x:6379/0"),
        ("\"postgres://dana:p@w:1@x/db\"", "\"postgres://dana:[hidden]@x/db\""),
        ("mongodb://dana:pw-x1@a:1,b:2/db?w=1", "mongodb://dana:[hidden]@a:1,b:2/db?w=1"),
        ("mysql -udana -ppw-x1 shop", "mysql -udana -p[hidden] shop"),
        ("mysql -e 'use a; show b' -ppw-x1", "mysql -e 'use a; show b' -p[hidden]"),
        (
            "docker login -u dana -p \\\n  pw-x1 x.dev",
            "docker login -u dana -p \\\n  [hidden] x.dev",
        ),
        ("sshpass -p pw ssh -p 2222 dana@x", "sshpass -p [hidden] ssh -p 2222 dana@x"),
        ("docker login -u dana -p pw-x1 x.dev", "docker login -u dana -p [hidden] x.dev"),
        ("redis-cli -h x -a pw-x1 ping", "redis-cli -h x -a [hidden] ping"),
        ("PGPASSWORD=pw-x1 psql -p 5432", "PGPASSWORD=[hidden] psql -p 5432"),
        ("-H 'Authorization: Basic ZGFuYTpwdw=='", "-H 'Authorization: Basic [hidden]'"),
    ] {
        assert_eq!(redact(text), (want.to_string(), 1), "{text}");
    }
    let long = format!("https://dana:{}@x.dev", "pw-x1".repeat(900));
    assert!(!hid(&long).contains("pw"));
    for text in [
        "git clone git@github.com:owner/repo",
        "ssh dana@x.dev -p 2222",
        "curl http://x.dev:8080/a@b -u dana",
        "curl -u dana: https://x.dev/@scope/a:b@c",
        "docker run -u 1000:1000 -p 80:80 x",
        "docker run --name mysql -p3306:3306 --user app:app mysql:8",
        "-u 1000:1000",
        "ssh login -p 2222",
        "gh auth login -p https",
        "date -u +%H:%M:%S",
        "now=$(date -u +%H:%M)",
        "rsync -u x.dev:/srv/a .",
        "git push -u origin HEAD:main",
        "mysql -u dana -p shop",
        "systemctl --user status",
        "Basic usage: see https://x.dev",
    ] {
        assert_eq!(redact(text), (text.to_string(), 0));
    }
    // in a command that a program broke into rows: between its words, a word alone when it has more than a row, or at
    // the last column. No character of a password stands elsewhere in these
    for command in [
        "docker exec -i db mysql -h db.x.dev -u dana -pZ!7Z!7Z!7 shop",
        "docker login -u dana -p Z!7Z!7Z!7 x.dev",
        "curl -s -o out.html -u dana:Z!7Z!7Z!7 https://x.dev/a",
        "git clone https://dana:Z!7Z!7Z!7Z!7Z!7Z!7Z!7Z!7Z!7Z!7Z!7Z!7Z!7@git.x.dev/books/shop.git",
    ] {
        for (wide, (left, right)) in (8..=97).flat_map(|w| [("", ""), ("      ", ""), ("│ ", " │")].map(|f| (w, f))) {
            let mut rows = vec![String::new()];
            for w in command.split(' ') {
                let row = rows.last_mut().unwrap();
                if !row.is_empty() && row.len() + 1 + w.len() <= wide {
                    *row += &format!(" {w}");
                    continue;
                }
                let parts = w.as_bytes().chunks(wide).map(|c| String::from_utf8(c.into()).unwrap());
                rows.extend(parts);
            }
            let draw = |rows: &[String]| rows.iter().map(|r| format!("{left}{r:<wide$}{right}\n")).collect::<String>();
            let (out, _) = redact_rows(&draw(&rows[1..]));
            assert!(
                !out.contains(['Z', '!', '7']) && (wide < 20 || out.contains("dana")),
                "{wide}:\n{out}"
            );
            // cut at the last column, in the middle of a word too
            let rows: Vec<String> = command
                .as_bytes()
                .chunks(wide)
                .map(|c| String::from_utf8(c.into()).unwrap())
                .collect();
            let (out, _) = redact_rows(&draw(&rows));
            assert!(wide < 20 || !out.contains(['Z', '!', '7']), "cut at {wide}:\n{out}");
        }
    }
    // a flag before a text hides more of it and never less (#3119)
    let pairs = [
        ("Bearer abcdefgh", "Bearer [hidden]"),
        ("secret=\"my long phrase\"", "secret=\"[hidden]\""),
        ("token: hunter22", "token: [hidden]"),
        ("password = 'two words' x", "password = '[hidden]' x"),
        ("-H x-api-key:abcdefgh", "-H x-api-key:[hidden]"),
        ("\"db_password\": \"abcdefgh\"", "\"db_password\": \"[hidden]\""),
    ];
    for (text, alone) in cases.into_iter().chain(pairs) {
        assert_eq!(hid(text), alone);
        let (head, tail) = alone.split_once("[hidden]").unwrap();
        let secret = &text[head.len()..text.len() - tail.len()];
        for flag in ["--token", "--db-password", "--api-key  ", "--password\n", "--password x --token"] {
            let out = hid(&format!("run {flag} {text}"));
            assert!(secret.split(' ').all(|w| !out.contains(w)), "{flag} {text}: {out}");
        }
    }
    // a program breaks a long key into rows of its own, in a box, a quote or behind an indent (#3301)
    for (text, alone) in cases {
        let (head, tail) = alone.split_once("[hidden]").unwrap();
        let key = &text[head.len()..text.len() - tail.len()];
        // one of them is a key only behind a `:`
        if hid(key) == key {
            continue;
        }
        for (first, (left, right)) in (1..key.len()).flat_map(|n| [("", ""), ("     ", ""), ("│ ", " │")].map(|f| (n, f))) {
            let (a, mut rest) = key.split_at(first);
            let (mut rows, w) = (vec![format!("see {a}")], first + 4);
            while !rest.is_empty() {
                let (row, more) = rest.split_at(rest.len().min(w));
                (rows, rest) = ([rows, vec![row.into()]].concat(), more);
            }
            let drawn: Vec<String> = rows.iter().map(|r| format!("{left}{r:<w$}{right}")).collect();
            let (out, n) = redact_rows(&drawn.join("\n"));
            let part = |r: &str| format!("{left}{}[hidden]", if r.starts_with("see ") { "see " } else { "" });
            let whole = out.lines().zip(&rows).all(|(l, r)| l.starts_with(&part(r)));
            assert!(whole && n == 1, "{drawn:?}: {n} {out}");
        }
    }
    // a long value under its name
    let under = redact_rows("Authorization: Bearer\n  abcdefghijklmnopqrstu\n  vwxyz0123456789 end");
    assert_eq!(under, ("Authorization: Bearer\n  [hidden]\n  [hidden] end".into(), 1));
    for (rows, want, n) in [
        ("password: abcd!\n  $efgh:ij\n", "password: [hidden]\n  [hidden]\n", 1),
        // the row under a whole key can have one of its own, found by a name or a start
        ("token: abcdefgh1234\nsecret: hunter22", "token: [hidden]\n[hidden] [hidden]", 2),
        (
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abcdefgh1\neyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abcdefgh2",
            "[hidden]\n[hidden]",
            2,
        ),
        (
            "API_KEY=sk-ant-api03-abcdefghijklmnop\n-----BEGIN RSA PRIVATE KEY-----\nMIIx\nabc",
            "API_KEY=[hidden]\n[hidden]",
            2,
        ),
    ] {
        assert_eq!(redact_rows(rows), (want.into(), n));
    }
    for list in [
        "src/a.rs\n  src/bb.rs\n",
        "0123456789abcdef\nabc1234 Fix it\ndef5678\n",
        "│ one two │\n│ three   │",
    ] {
        assert_eq!(redact_rows(list), (list.into(), 0));
    }
}

#[test]
fn a_named_secret_keeps_its_name() {
    assert_eq!(
        redact("password: hunter22 and Bearer abcdef"),
        ("password: [hidden] and Bearer [hidden]".into(), 2)
    );
    assert_eq!(hid("API-KEY = s3cr3t!"), "API-KEY = [hidden]");
    assert_eq!(hid("héllo ✓ token=ñandú42 ok"), "héllo ✓ token=[hidden] ok");
    assert_eq!(hid("x --db-password hunter2 -v"), "x --db-password [hidden] -v");
    let plain = "the password field, --token --verbose, --password\nnext, --grep=token main..dev";
    assert_eq!(hid(plain), plain);
}

#[test]
fn a_quoted_or_camelcase_secret_name_has_its_value_hidden() {
    let rows = [
        ("JSON", r#""password": "hunter2hunter2""#, r#""password": "[hidden]""#),
        ("JSON, joined", r#""db_password": "abcdefgh","#, r#""db_password": "[hidden]","#),
        ("single quotes", "'api_key': 'abcdefgh'", "'api_key': '[hidden]'"),
        ("camelCase", "myApiKey=abcdefgh", "myApiKey=[hidden]"),
        ("camelCase, colon", "dbPassword: hunter2x", "dbPassword: [hidden]"),
        (
            "a quoted value with spaces",
            "password: \"two words here\"",
            "password: \"[hidden]\"",
        ),
        // the tradeoff (#593): a typed field named for a secret loses its type
        ("a field's type", "user_password: String,", "user_password: [hidden]"),
    ];
    for (row, input, want) in rows {
        assert_eq!(redact(input), (want.to_string(), 1), "{row}: {input}");
    }
}
