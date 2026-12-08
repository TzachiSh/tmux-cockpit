//! #1817: `accounts token`'s capture of a setup-token from what `claude setup-token` prints, with
//! no terminal, no claude and no real token. Each case's output is made here around a made-up
//! token, in the nine shapes the #1817 rig's stand-in printer gave: five the capture takes and
//! four it refuses. Then where an account's token file is.
use cockpit_tui::fleet::accounts_token::{Capture, place, token_path};
use std::os::unix::fs::PermissionsExt;

const ALPHA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";

/// A made-up token of 108 characters, the shape of a setup-token, told apart by `tag`.
fn fake(tag: &str) -> String {
    let head = format!("sk-ant-oat01-zzFAKE{tag}");
    let tail: String = (0..108 - head.len()).map(|i| ALPHA[(i * 7 + tag.len()) % 64] as char).collect();
    head + &tail
}

/// What the printer says around `token`, its export line naming `export`.
fn body(token: &str, export: &str) -> Vec<String> {
    vec![
        "\x1b[1mClaude Code setup-token (stand-in)\x1b[0m".to_string(),
        "Opening the browser to sign in...".to_string(),
        "\x1b[32m✓\x1b[0m Long-lived authentication token created successfully!".to_string(),
        String::new(),
        "Your OAuth token (valid for one year):".to_string(),
        String::new(),
        format!("  \x1b[1m{token}\x1b[0m"),
        String::new(),
        "Store this token securely. You won't be able to see it again.".to_string(),
        String::new(),
        format!("Use this token by setting: export CLAUDE_CODE_OAUTH_TOKEN={export}"),
    ]
}

/// Each line cut every 80 characters, as a program writing into a pipe cuts it, its colours
/// dropped first so that the cut counts what is drawn.
fn cut80(lines: &[String]) -> Vec<String> {
    let mut out = vec![];
    for line in lines {
        let mut plain: Vec<char> = vec![];
        let mut it = line.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\x1b' && it.peek() == Some(&'[') {
                while it.next().is_some_and(|c| c != 'm') {}
            } else {
                plain.push(c);
            }
        }
        let mut rest = plain.as_slice();
        while rest.len() > 80 {
            out.push(rest[..80].iter().collect());
            rest = &rest[80..];
        }
        out.push(rest.iter().collect());
    }
    out
}

/// The output fed in `chunks`: what the capture showed, and what it took.
fn run(chunks: &[String]) -> (String, Result<String, String>) {
    let mut cap = Capture::new();
    let mut shown = vec![];
    for c in chunks {
        shown.extend(cap.feed(c.as_bytes()));
    }
    let (rest, got) = cap.end();
    shown.extend(rest);
    (String::from_utf8(shown).unwrap(), got)
}

/// `lines` as one chunk, each line ended.
fn whole(lines: &[String]) -> Vec<String> {
    vec![lines.iter().map(|l| format!("{l}\n")).collect()]
}

/// No 12 characters of `token` in a row are in `shown`.
fn hidden(shown: &str, token: &str) -> bool {
    let t: Vec<char> = token.chars().collect();
    t.windows(12).all(|w| !shown.contains(&w.iter().collect::<String>()))
}

/// A case the capture takes: the token whole, none of it shown, and the lines around it shown.
fn takes(chunks: &[String]) -> String {
    let token = fake("cap");
    let (shown, got) = run(chunks);
    assert_eq!(got, Ok(token.clone()), "{shown}");
    assert!(hidden(&shown, &token), "{shown}");
    for words in ["Long-lived authentication token created", "You won't be able to see it again"] {
        assert!(shown.contains(words), "{words}: {shown}");
    }
    shown
}

/// A case the capture refuses: why, and no token shown.
fn refuses(chunks: &[String], why: &str) {
    let (shown, got) = run(chunks);
    assert_eq!(got, Err(why.to_string()), "{shown}");
    assert!(hidden(&shown, &fake("cap")) && hidden(&shown, &fake("cap2nd")), "{shown}");
}

#[test]
fn a_plain_output_shows_every_line_but_the_tokens() {
    let t = fake("cap");
    let shown = takes(&whole(&body(&t, &t)));
    assert!(
        shown.contains("Your OAuth token (valid for one year):\n\n\nStore this token"),
        "{shown}"
    );
}

#[test]
fn a_token_cut_at_80_columns_is_joined_from_its_lines() {
    let t = fake("cap");
    takes(&whole(&cut80(&body(&t, &t))));
}

#[test]
fn a_cut_inside_the_start_of_a_token_is_joined_too() {
    let t = fake("cap");
    let lead = "Copy the token below into the cockpit capture prompt when it asks: x  ";
    assert_eq!(lead.len(), 70);
    let mut lines = body(&t, &t)[..9].to_vec();
    lines.push(format!("{lead}{t}"));
    takes(&whole(&cut80(&lines)));
}

#[test]
fn a_token_over_two_rows_of_a_box_is_joined() {
    let t = fake("cap");
    let text = [
        "Your OAuth token (valid for one year):",
        "",
        &t[..76],
        &t[76..],
        "",
        "Store this token securely. You won't be able to see it again.",
    ];
    let mut lines = vec!["✓ Long-lived authentication token created successfully!".to_string()];
    lines.push(format!("╭{}╮", "─".repeat(78)));
    lines.extend(text.iter().map(|t| format!("│ {t:<76} │")));
    lines.push(format!("╰{}╯", "─".repeat(78)));
    takes(&whole(&lines));
}

#[test]
fn a_line_that_waits_for_input_is_shown_before_it_ends() {
    let t = fake("cap");
    let head = body(&t, &t);
    let first = format!("{}\n{}\nPaste code here if prompted > ", head[0], head[1]);
    let mut cap = Capture::new();
    let before = String::from_utf8(cap.feed(first.as_bytes())).unwrap();
    assert!(
        before.ends_with("Opening the browser to sign in...\nPaste code here if prompted > "),
        "{before}"
    );
    let rest: String = std::iter::once("\n".to_string())
        .chain(head[2..].iter().map(|l| format!("{l}\n")))
        .collect();
    takes(&[first, rest]);
}

#[test]
fn a_token_that_ends_at_the_edge_with_text_after_it_is_refused() {
    let t = fake("cap");
    let lead = format!("{:<52}", "Your OAuth token, on the next lines in full:");
    let mut lines = vec!["✓ Long-lived authentication token created successfully!".to_string()];
    lines.extend(cut80(&[format!("{lead}{t}")]));
    lines.push("Store this token securely. You won't be able to see it again.".to_string());
    refuses(
        &whole(&lines),
        "the token reaches the 80-column edge and the next line does not go on with it, so it may be cut",
    );
}

#[test]
fn an_output_with_no_token_is_refused() {
    let mut lines = body("(none: sign-in was cancelled)", "(none)")[..6].to_vec();
    lines.push("Error: sign-in was cancelled.".to_string());
    refuses(&whole(&lines), "no setup-token in the output");
}

#[test]
fn an_output_with_two_different_tokens_is_refused() {
    refuses(&whole(&body(&fake("cap"), &fake("cap2nd"))), "2 different tokens in the output");
}

#[test]
fn a_token_folder_with_group_or_other_bits_is_refused_and_nothing_is_written() {
    let dir = std::env::temp_dir().join(format!("cockpit-accounts-token-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tokens = dir.join("tmux-cockpit/tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o755)).unwrap();
    let file = tokens.join("2");
    let got = place(&file, &fake("cap"));
    let left = std::fs::read_dir(&tokens).unwrap().count();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        Err(format!(
            "{} is not a private folder: it has mode 755: chmod 700 it",
            tokens.display()
        ))
    );
    assert_eq!(left, 0);
}

#[test]
fn the_token_file_is_under_xdg_config_home_else_home_config() {
    let p = |c, h| token_path(c, h, "2").map(|p| p.display().to_string());
    assert_eq!(p(Some("/c"), Some("/h")), Some("/c/tmux-cockpit/tokens/2".to_string()));
    assert_eq!(p(Some("c"), Some("/h")), Some("/h/.config/tmux-cockpit/tokens/2".to_string()));
    assert_eq!(p(None, Some("/h")), Some("/h/.config/tmux-cockpit/tokens/2".to_string()));
    assert_eq!(p(None, Some("h")), None);
}
