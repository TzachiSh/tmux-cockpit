//! The pure halves of the panel: redaction, the envelope, routing, examples and
//! the session sniff. No test here sets a variable of its own; panel_env.rs
//! does. The binary takes one fixed environment instead (#957).

use cockpit_tui::panel::redact::redact;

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
    let plain = "the password field, --token --verbose, --password\nnext";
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
