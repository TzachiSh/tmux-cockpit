//! #1817: `accounts token`'s capture of a setup-token from what `claude setup-token` prints, with
//! no terminal, no claude and no real token. Each case's output is made here around a made-up
//! token: first the nine shapes the #1817 rig's stand-in printer gave, five the capture takes and
//! four it refuses, then the cases #2254's review added, then where an account's token file is.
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

/// Each line cut every `width` characters, as a program writing into a pipe cuts it, its colours
/// dropped first so that the cut counts what is drawn.
fn cut(lines: &[String], width: usize) -> Vec<String> {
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
        while rest.len() > width {
            out.push(rest[..width].iter().collect());
            rest = &rest[width..];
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
    takes(&whole(&cut(&body(&t, &t), 80)));
}

#[test]
fn a_cut_inside_the_start_of_a_token_is_joined_too() {
    let t = fake("cap");
    let lead = "Copy the token below into the cockpit capture prompt when it asks: x  ";
    assert_eq!(lead.len(), 70);
    let mut lines = body(&t, &t)[..9].to_vec();
    lines.push(format!("{lead}{t}"));
    takes(&whole(&cut(&lines, 80)));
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
    lines.extend(cut(&[format!("{lead}{t}")], 80));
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

/// A token cut at the 80-column edge whose tail the next line holds with text after it: the
/// capture is refused, and that line is not shown at all (#2254).
#[test]
fn a_line_that_holds_the_tail_of_a_cut_token_and_text_is_not_shown() {
    let t = fake("cap");
    let lead = "Copy this token when it asks: ";
    let mut lines = vec!["Your OAuth token:".to_string()];
    lines.extend(cut(&[format!("{lead}{t} then press Enter.")], 80));
    assert_eq!(lines[2], format!("{} then press Enter.", &t[50..]));
    let (shown, got) = run(&whole(&lines));
    assert_eq!(shown, "Your OAuth token:\n");
    assert_eq!(
        got,
        Err("the token reaches the 80-column edge and the next line does not go on with it, so it may be cut".to_string())
    );
}

/// The start of a token at the 80-column edge, and a next line of token characters that does not
/// make a token with it: refused, and neither line shown (#2254).
#[test]
fn a_token_start_at_the_edge_that_the_next_line_makes_no_token_of_is_refused() {
    let lead = format!("{:<70}", "The token follows:");
    let lines = [format!("{lead}sk-ant-oat"), "Zebra".to_string(), "Done.".to_string()];
    let (shown, got) = run(&whole(&lines));
    assert_eq!(shown, "Done.\n");
    assert_eq!(got, Err("a token cut at the 80-column edge could not be put together".to_string()));
}

/// A token in a terminal link (OSC 8), cut where the 80th column is drawn: the link's escapes take
/// no column, so the cut is at the edge and the token is joined (#2254).
#[test]
fn a_token_in_a_terminal_link_is_joined_by_the_columns_it_draws() {
    let t = fake("cap");
    let (open, close) = ("\x1b]8;;https://example.invalid/t\x1b\\", "\x1b]8;;\x1b\\");
    let mut lines = body(&t, &t);
    lines[6] = format!("  {open}{}", &t[..78]);
    lines.insert(7, format!("{}{close}", &t[78..]));
    takes(&whole(&lines));
}

/// A token between two-byte escapes (save and restore the cursor), cut where the 80th column is
/// drawn: the escapes take no column, so the token is joined (#2254).
#[test]
fn a_token_between_two_byte_escapes_is_joined_by_the_columns_it_draws() {
    let t = fake("cap");
    let mut lines = body(&t, &t);
    lines[6] = format!("\x1b7  {}", &t[..78]);
    lines.insert(7, format!("{}\x1b8", &t[78..]));
    takes(&whole(&lines));
}

/// A token after a device control string (an XTGETTCAP query), cut where the 80th column is drawn:
/// the string takes no column, so the token is joined (#2254).
#[test]
fn a_token_after_a_device_control_string_is_joined_by_the_columns_it_draws() {
    let t = fake("cap");
    let mut lines = body(&t, &t);
    lines[6] = format!("  \x1bP+q544e\x1b\\{}", &t[..78]);
    lines.insert(7, t[78..].to_string());
    takes(&whole(&lines));
}

/// A printer that cuts at 100 columns: the token is cut in its body, cut with text after its tail,
/// or cut in its start. Each is refused, and no line that holds a part of the token is shown, the
/// line that ends in its start neither (#2254).
#[test]
fn a_token_cut_at_another_width_is_refused_and_no_part_of_it_is_shown() {
    let t = fake("cap");
    let near = format!("{:<95}", "Your OAuth token:");
    for (lead, after) in [
        ("Your OAuth token: ", ""),
        ("Your OAuth token: ", " then press Enter."),
        (near.as_str(), ""),
    ] {
        let mut lines = vec!["Done signing in.".to_string()];
        lines.extend(cut(&[format!("{lead}{t}{after}")], 100));
        lines.extend(["".to_string(), "Store this token.".to_string()]);
        let (shown, got) = run(&whole(&lines));
        assert_eq!(shown, "Done signing in.\n\nStore this token.\n", "{lines:?}");
        assert_eq!(
            got,
            Err("a token ends a line and the next line goes on with token characters, so it may be cut".to_string()),
            "{lines:?}"
        );
    }
}

/// After a token that ends its line, the next line is shown before it ends only once its first
/// word cannot go on with the token (#2254).
#[test]
fn a_line_after_a_token_is_shown_before_it_ends_only_once_it_cannot_go_on_with_it() {
    let t = fake("cap");
    let mut cap = Capture::new();
    let tail = cap.feed(format!("Your OAuth token: {}\n{} then", &t[..82], &t[82..]).as_bytes());
    assert_eq!(String::from_utf8(tail).unwrap(), "");
    let mut cap = Capture::new();
    let prompt = cap.feed(format!("Your OAuth token: {t}\n> paste it here: ").as_bytes());
    assert_eq!(String::from_utf8(prompt).unwrap(), "> paste it here: ");
}

/// `lines` each ended, each as its own chunk.
fn apart(lines: &[String]) -> Vec<String> {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// `lines` ended and joined into one chunk.
fn joined(lines: &[String]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// A line shown in part before it ends, that then ends in a token's start short of the edge, and a
/// next line that goes on with it: a newline ends the shown part, and the rest is not shown (#2254).
#[test]
fn a_line_shown_in_part_whose_token_start_the_next_line_goes_on_with_is_ended() {
    let t = fake("cap");
    let chunks = [
        "Your OAuth token: ".to_string(),
        format!("{}\n{}\n", &t[..13], &t[13..]),
        "\nDone.\n".to_string(),
    ];
    let (shown, got) = run(&chunks);
    assert_eq!(shown, "Your OAuth token: \n\nDone.\n");
    assert_eq!(
        got,
        Err("a token ends a line and the next line goes on with token characters, so it may be cut".to_string())
    );
}

/// A line shown in part before it ends, that then fills the 80 columns with a token's start at the
/// edge: a newline ends the shown part, and the token is joined from the next line (#2254).
#[test]
fn a_line_shown_in_part_that_ends_at_the_edge_in_a_token_start_is_ended() {
    let t = fake("cap");
    let lines = body(&t, &t);
    let lead = format!("{:<67}", "Copy the token, then type Enter:");
    let rest = format!("{}\n{}\n{}", &t[..13], &t[13..], joined(&lines[7..]));
    let shown = takes(&[joined(&lines[..6]), lead.clone(), rest]);
    assert!(shown.contains(&format!("{lead}\n\nStore this token")), "{shown}");
}

/// A line shown in part before it ends, that then holds a whole token: a newline ends the shown
/// part, and the token is not shown (#2254).
#[test]
fn a_line_shown_in_part_that_then_holds_a_token_is_ended() {
    let t = fake("cap");
    let lines = body(&t, &t);
    let rest = format!("{t}\n{}", joined(&lines[7..]));
    let shown = takes(&[joined(&lines[..6]), "Token: ".to_string(), rest]);
    assert!(shown.contains("Token: \n\nStore this token"), "{shown}");
}

/// An output whose last line ends in a token's start: the line is shown at the end (#2254).
#[test]
fn a_last_line_that_ends_in_a_token_start_is_shown_at_the_end() {
    let t = fake("cap");
    let mut lines = body(&t, &t);
    lines.extend([String::new(), "Each token starts with sk-".to_string()]);
    let shown = takes(&apart(&lines));
    assert!(shown.ends_with("\nEach token starts with sk-\n"), "{shown}");
}

/// An output that ends on a token at the 80-column edge: it may be cut, so it is refused (#2254).
#[test]
fn an_output_that_ends_on_a_token_at_the_edge_is_refused() {
    let t = fake("cap");
    let mut lines = body(&t, &t)[..6].to_vec();
    lines.push(format!("  {}", &t[..78]));
    refuses(
        &apart(&lines),
        "the token reaches the 80-column edge and the next line does not go on with it, so it may be cut",
    );
}

/// A token in the link of a terminal hyperlink: the text drawn holds no token, the bytes do, so
/// the line is not shown (#2254).
#[test]
fn a_line_with_a_token_in_an_escape_payload_is_not_shown() {
    let t = fake("cap");
    let mut lines = body(&t, &t);
    lines.insert(
        2,
        format!("Open \x1b]8;;https://example.invalid/?t={t}\x1b\\the sign-in page\x1b]8;;\x1b\\"),
    );
    let shown = takes(&whole(&lines));
    assert!(!shown.contains("the sign-in page"), "{shown}");
}

/// A line not ended yet whose token start an escape splits: none of it is shown before it ends,
/// and none after (#2254).
#[test]
fn a_line_not_ended_yet_with_a_token_start_an_escape_splits_is_not_shown() {
    let t = fake("cap");
    let lines = body(&t, &t);
    let open = format!("  {}\x1b[1m{}", &t[..4], &t[4..]);
    let rest = format!("\x1b[0m\n{}", joined(&lines[7..]));
    takes(&[joined(&lines[..6]), open, rest]);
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
