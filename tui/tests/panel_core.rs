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
        ("ghp_abcdefghijABCDEFGHIJ12", "[hidden]"),
        ("github_pat_11AAAAAAA_bbbbbbbbbbbbbbbb", "[hidden]"),
        ("id AKIAABCDEFGHIJKLMNOP.", "id [hidden]."),
        ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abcd", "[hidden]"),
        ("xoxb-1234567890-abc", "[hidden]"),
        ("abcdefghij-abcdefghijklmnopqrstuv", "[hidden]"),
    ];
    for (input, want) in cases {
        assert_eq!(redact(input), (want.to_string(), 1), "{input}");
    }
}
