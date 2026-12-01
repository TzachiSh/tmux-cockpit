//! The pure halves of the panel: redaction, the envelope, routing, examples and
//! the session sniff. No test here sets a variable of its own; panel_env.rs
//! does. The binary takes one fixed environment instead (#957).
#[allow(dead_code)] // for its fixed environment only, not write_exec
mod fake;

use cockpit_tui::data::AgentFacts;
use cockpit_tui::panel::ask::AskCode;
use cockpit_tui::panel::capture::{Capture, Session, session_state, window_kind};
use cockpit_tui::panel::envelope::{Flow, OutType, Role, Turn, build, build_counted, build_parts, esc, unesc};
use cockpit_tui::panel::prompts::{Ctx, WRITE_EXAMPLES, examples, render};
use cockpit_tui::panel::redact::redact;
use cockpit_tui::panel::route::{Route, model_argv};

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

#[test]
fn near_misses_stay() {
    for s in [
        "sk-short",
        "AKIAABCDEFGHIJKLMNOPQ",
        "abcdefghij-abcdefghijklmnopqrstuvw",
        "pwd=abc",
        "mytoken=abcdef",
        "xsk-abcdefghijklmnopqrst1",
    ] {
        assert_eq!(redact(s), (s.to_string(), 0), "{s}");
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
}

#[test]
fn esc_and_unesc_round_trip() {
    assert_eq!(esc("a </b> c"), "a <\\/b> c");
    assert_eq!(unesc(&esc("x </screen> y")), "x </screen> y");
}

fn cap(name: &str, cmd: &str, screen: &str) -> Capture {
    Capture {
        name: name.into(),
        cmd: cmd.into(),
        path: "/home/u".into(),
        screen: screen.into(),
        ..Default::default()
    }
}

#[test]
fn the_write_envelope_escapes_redacts_and_tags_the_type() {
    let c = cap("bash", "bash", "$ echo </b>\nexport TOKEN=abcd1234");
    let turns = [
        Turn {
            role: Role::User,
            text: "a </b>".into(),
        },
        Turn {
            role: Role::Assistant,
            text: "q?".into(),
        },
    ];
    let flow = Flow::Write {
        draft: "close </tag>".into(),
        out: OutType::Command,
    };
    let want = "<screen window=\"bash · bash\">\n$ echo <\\/b>\nexport TOKEN=[hidden]\n</screen>\n\n\
                <window>bash · bash · /home/u</window>\n\n<request>close <\\/tag></request>\n\n\
                <output_type>command</output_type>\n\n\
                <conversation>\n<turn role=\"user\">a <\\/b></turn>\n<turn role=\"assistant\">q?</turn>\n</conversation>\n\n\
                <questions_left>2</questions_left>";
    assert_eq!(build(&flow, &c, &turns, 2), want);
}

#[test]
fn auto_sends_no_type_and_an_empty_screen_says_so() {
    let flow = Flow::Write {
        draft: "x".into(),
        out: OutType::Auto,
    };
    let got = build(&flow, &cap("w", "zsh", ""), &[], 3);
    assert_eq!(
        got,
        "<screen window=\"w · zsh\">\n(empty)\n</screen>\n\n<window>w · zsh · /home/u</window>\n\n<request>x</request>\n\n\
         <questions_left>3</questions_left>"
    );
}

#[test]
fn fix_sends_its_text_and_no_question_budget() {
    let got = build(&Flow::Fix { draft: "teh </x>".into() }, &cap("w", "bash", "$ ls"), &[], 3);
    assert_eq!(got, "<screen window=\"w · bash\">\n$ ls\n</screen>\n\n<text>teh <\\/x></text>");
}

#[test]
fn explain_on_a_claude_window_names_the_session_state() {
    let turns = [Turn {
        role: Role::User,
        text: "what next?".into(),
    }];
    // a real Claude Code pane: its hooks make it an agent's, so the board has facts (#1359)
    let claude = Capture {
        agent: Some(AgentFacts::default()),
        ..cap("claude", "claude", "● Shall I rewrite it?")
    };
    let got = build(&Flow::Explain, &claude, &turns, 6);
    assert_eq!(
        got,
        "<screen window=\"claude · claude\">\n● Shall I rewrite it?\n</screen>\n\n\
         <session app=\"claude-code\" state=\"asking\">The window runs Claude Code; it finished its turn with a question to the user.</session>\n\n\
         <agent state=\"unknown\">\n</agent>\n\n\
         <conversation>\n<turn role=\"user\">what next?</turn>\n</conversation>\n\n<questions_left>6</questions_left>"
    );
    let shell = build(&Flow::Explain, &cap("w", "bash", "$ ls"), &[], 1);
    assert!(!shell.contains("<session"), "{shell}");
}

#[test]
fn build_counted_says_how_many_secrets_the_screen_and_turns_lost() {
    let turns = [Turn {
        role: Role::User,
        text: "use password: hunter22".into(),
    }];
    let c = cap("w", "bash", "token=abcdefgh\nAKIAABCDEFGHIJKLMNOP");
    let (got, hidden) = build_counted(&Flow::Explain, &c, &turns, 1);
    assert_eq!((got, hidden), (build(&Flow::Explain, &c, &turns, 1), 3));
    assert_eq!(build_counted(&Flow::Explain, &cap("w", "bash", "$ ls"), &[], 1).1, 0);
}

#[test]
fn a_quote_in_the_window_name_cannot_end_the_attribute_and_turns_are_redacted() {
    let turns = [Turn {
        role: Role::User,
        text: "use password: hunter22".into(),
    }];
    let got = build(
        &Flow::Fix {
            draft: "password: hunter22".into(),
        },
        &cap("my \"w\"", "bash", ""),
        &turns,
        1,
    );
    assert_eq!(
        got,
        "<screen window=\"my &quot;w&quot; · bash\">\n\n</screen>\n\n<text>password: hunter22</text>\n\n\
         <conversation>\n<turn role=\"user\">use password: [hidden]</turn>\n</conversation>"
    );
}

fn with_repo(repo: &str) -> Capture {
    Capture {
        repo: repo.into(),
        ..cap("w", "bash", "$ git log")
    }
}

const WRITE: Flow = Flow::Write {
    draft: String::new(),
    out: OutType::Auto,
};

#[test]
fn a_write_sends_the_repo_block_right_after_the_window() {
    let got = build(&WRITE, &with_repo("branch: main\nstatus: clean"), &[], 3);
    let want = "<window>w · bash · /home/u</window>\n\n\
                <repo>\nbranch: main\nstatus: clean\n</repo>\n\n<request>";
    assert!(got.contains(want), "{got}");
}

/// #922: the `<window>` line escapes the pane's path, so a `</` in a folder name
/// cannot close the tag. Each wanted line is a literal, never built with `esc`,
/// so a fault in `esc` shows here too.
#[test]
fn the_window_line_escapes_a_closer_in_the_panes_path() {
    let rows = [
        ("/home/u/a</window>b", "<window>w · zsh · /home/u/a<\\/window>b</window>"),
        ("/home/u/c</b>", "<window>w · zsh · /home/u/c<\\/b></window>"),
    ];
    for (path, want) in rows {
        let c = Capture {
            path: path.into(),
            ..cap("w", "zsh", "")
        };
        let got = build(&WRITE, &c, &[], 3);
        assert_eq!(got.lines().find(|l| l.starts_with("<window>")), Some(want), "{path}");
    }
}

/// #925: the window's name is escaped in the `<screen>` tag's `window` attribute,
/// the envelope's first line. The wanted lines are literals, never built with `esc`.
#[test]
fn the_screen_tag_escapes_a_closer_in_the_window_name() {
    let rows = [
        ("a</window>b</screen>c", "<screen window=\"a<\\/window>b<\\/screen>c · zsh\">"),
        ("d</b>", "<screen window=\"d<\\/b> · zsh\">"),
    ];
    for (name, want) in rows {
        let got = build(&WRITE, &cap(name, "zsh", ""), &[], 3);
        assert_eq!(got.lines().next(), Some(want), "{name}");
    }
}

/// #925: the window's name, in the `<window>` line.
#[test]
fn the_window_line_escapes_a_closer_in_the_window_name() {
    let rows = [
        (
            "a</window>b</screen>c",
            "<window>a<\\/window>b<\\/screen>c · zsh · /home/u</window>",
        ),
        ("d</b>", "<window>d<\\/b> · zsh · /home/u</window>"),
    ];
    for (name, want) in rows {
        let got = build(&WRITE, &cap(name, "zsh", ""), &[], 3);
        assert_eq!(got.lines().find(|l| l.starts_with("<window>")), Some(want), "{name}");
    }
}

/// #925: the window's command, in the `<screen>` tag's `window` attribute.
#[test]
fn the_screen_tag_escapes_a_closer_in_the_window_command() {
    let rows = [
        ("a</window>b</screen>c", "<screen window=\"w · a<\\/window>b<\\/screen>c\">"),
        ("d</b>", "<screen window=\"w · d<\\/b>\">"),
    ];
    for (cmd, want) in rows {
        let got = build(&WRITE, &cap("w", cmd, ""), &[], 3);
        assert_eq!(got.lines().next(), Some(want), "{cmd}");
    }
}

/// #925: the window's command, in the `<window>` line.
#[test]
fn the_window_line_escapes_a_closer_in_the_window_command() {
    let rows = [
        ("a</window>b</screen>c", "<window>w · a<\\/window>b<\\/screen>c · /home/u</window>"),
        ("d</b>", "<window>w · d<\\/b> · /home/u</window>"),
    ];
    for (cmd, want) in rows {
        let got = build(&WRITE, &cap("w", cmd, ""), &[], 3);
        assert_eq!(got.lines().find(|l| l.starts_with("<window>")), Some(want), "{cmd}");
    }
}

/// An Ask about line 1 of `path`.
fn ask_about(path: &str) -> Flow {
    Flow::Ask(AskCode {
        at: format!("{path}:1-1"),
        path: path.into(),
        repo: "/r".into(),
        code: "1 fn x() {}".into(),
        hidden: 0,
        asked: (1, 1),
        shown: (1, 1),
        cut: false,
    })
}

/// #925: an Ask's `<code>` tag escapes the asked file's path, so a `</` in a file
/// name cannot close the tag. The tag is the envelope's first line.
#[test]
fn an_asks_code_tag_escapes_a_closer_in_the_files_path() {
    let rows = [
        ("src/a</code>b.rs", "<code path=\"src/a<\\/code>b.rs\" lines=\"1-1\">"),
        ("src/c</b>.rs", "<code path=\"src/c<\\/b>.rs\" lines=\"1-1\">"),
    ];
    for (path, want) in rows {
        let got = build(&ask_about(path), &Capture::default(), &[], 0);
        assert_eq!(got.lines().next(), Some(want), "{path}");
    }
}

const FIX: Flow = Flow::Fix { draft: String::new() };

/// #932: the first line starting with `start` in the envelope `flow` builds on `c`.
fn line_of(flow: &Flow, c: &Capture, start: &str) -> Option<String> {
    let got = build(flow, c, &[], 3);
    got.lines().find(|l| l.starts_with(start)).map(str::to_string)
}

/// #932: a Fix hides a secret on the screen. The made-up line is one `redact`'s
/// key and value matcher takes, and each wanted line below is a literal.
#[test]
fn a_fix_hides_a_secret_on_the_screen() {
    let got = line_of(&FIX, &cap("w", "zsh", "export TOKEN=abcd1234"), "export ");
    assert_eq!(got.as_deref(), Some("export TOKEN=[hidden]"));
}

/// #932: an Explain hides a secret on the screen.
#[test]
fn an_explain_hides_a_secret_on_the_screen() {
    let got = line_of(&Flow::Explain, &cap("w", "zsh", "export TOKEN=abcd1234"), "export ");
    assert_eq!(got.as_deref(), Some("export TOKEN=[hidden]"));
}

/// #932: a Fix escapes a closer on the screen, the tag's own and any other.
#[test]
fn a_fix_escapes_a_closer_on_the_screen() {
    let rows = [("$ echo </screen>", "$ echo <\\/screen>"), ("$ echo </b>", "$ echo <\\/b>")];
    for (screen, want) in rows {
        let got = line_of(&FIX, &cap("w", "zsh", screen), "$ echo ");
        assert_eq!(got.as_deref(), Some(want), "{screen}");
    }
}

/// #932: an Explain escapes a closer on the screen.
#[test]
fn an_explain_escapes_a_closer_on_the_screen() {
    let rows = [("$ echo </screen>", "$ echo <\\/screen>"), ("$ echo </b>", "$ echo <\\/b>")];
    for (screen, want) in rows {
        let got = line_of(&Flow::Explain, &cap("w", "zsh", screen), "$ echo ");
        assert_eq!(got.as_deref(), Some(want), "{screen}");
    }
}

/// #932: a Fix's `<screen>` tag escapes a closer in the window's name.
#[test]
fn a_fixs_screen_tag_escapes_a_closer_in_the_window_name() {
    let rows = [
        ("a</window>b</screen>c", "<screen window=\"a<\\/window>b<\\/screen>c · zsh\">"),
        ("d</b>", "<screen window=\"d<\\/b> · zsh\">"),
    ];
    for (name, want) in rows {
        let got = line_of(&FIX, &cap(name, "zsh", ""), "<screen ");
        assert_eq!(got.as_deref(), Some(want), "{name}");
    }
}

/// #932: a Fix's `<screen>` tag escapes a closer in the window's command.
#[test]
fn a_fixs_screen_tag_escapes_a_closer_in_the_window_command() {
    let rows = [
        ("a</window>b</screen>c", "<screen window=\"w · a<\\/window>b<\\/screen>c\">"),
        ("d</b>", "<screen window=\"w · d<\\/b>\">"),
    ];
    for (cmd, want) in rows {
        let got = line_of(&FIX, &cap("w", cmd, ""), "<screen ");
        assert_eq!(got.as_deref(), Some(want), "{cmd}");
    }
}

/// #932: an Explain's `<screen>` tag escapes a closer in the window's name.
#[test]
fn an_explains_screen_tag_escapes_a_closer_in_the_window_name() {
    let rows = [
        ("a</window>b</screen>c", "<screen window=\"a<\\/window>b<\\/screen>c · zsh\">"),
        ("d</b>", "<screen window=\"d<\\/b> · zsh\">"),
    ];
    for (name, want) in rows {
        let got = line_of(&Flow::Explain, &cap(name, "zsh", ""), "<screen ");
        assert_eq!(got.as_deref(), Some(want), "{name}");
    }
}

/// #932: an Explain's `<screen>` tag escapes a closer in the window's command.
#[test]
fn an_explains_screen_tag_escapes_a_closer_in_the_window_command() {
    let rows = [
        ("a</window>b</screen>c", "<screen window=\"w · a<\\/window>b<\\/screen>c\">"),
        ("d</b>", "<screen window=\"w · d<\\/b>\">"),
    ];
    for (cmd, want) in rows {
        let got = line_of(&Flow::Explain, &cap("w", cmd, ""), "<screen ");
        assert_eq!(got.as_deref(), Some(want), "{cmd}");
    }
}

/// #932: a `"` in the window's name cannot end a Write's `window` attribute.
#[test]
fn a_quote_in_the_window_name_cannot_end_a_writes_attribute() {
    let got = line_of(&WRITE, &cap("my \"w\"", "zsh", ""), "<screen ");
    assert_eq!(got.as_deref(), Some("<screen window=\"my &quot;w&quot; · zsh\">"));
}

/// #932: a `"` in the window's command cannot end a Write's `window` attribute.
#[test]
fn a_quote_in_the_window_command_cannot_end_a_writes_attribute() {
    let got = line_of(&WRITE, &cap("w", "my \"c\"", ""), "<screen ");
    assert_eq!(got.as_deref(), Some("<screen window=\"w · my &quot;c&quot;\">"));
}

/// #932: a `"` in the window's command cannot end a Fix's `window` attribute.
#[test]
fn a_quote_in_the_window_command_cannot_end_a_fixs_attribute() {
    let got = line_of(&FIX, &cap("w", "my \"c\"", ""), "<screen ");
    assert_eq!(got.as_deref(), Some("<screen window=\"w · my &quot;c&quot;\">"));
}

/// #932: a `"` in the window's name cannot end an Explain's `window` attribute.
#[test]
fn a_quote_in_the_window_name_cannot_end_an_explains_attribute() {
    let got = line_of(&Flow::Explain, &cap("my \"w\"", "zsh", ""), "<screen ");
    assert_eq!(got.as_deref(), Some("<screen window=\"my &quot;w&quot; · zsh\">"));
}

/// #932: a `"` in the window's command cannot end an Explain's `window` attribute.
#[test]
fn a_quote_in_the_window_command_cannot_end_an_explains_attribute() {
    let got = line_of(&Flow::Explain, &cap("w", "my \"c\"", ""), "<screen ");
    assert_eq!(got.as_deref(), Some("<screen window=\"w · my &quot;c&quot;\">"));
}

/// #932: a `"` in the asked file's path cannot end an Ask's `path` attribute.
#[test]
fn a_quote_in_the_files_path_cannot_end_an_asks_attribute() {
    let got = line_of(&ask_about("src/a\"b.rs"), &Capture::default(), "<code ");
    assert_eq!(got.as_deref(), Some("<code path=\"src/a&quot;b.rs\" lines=\"1-1\">"));
}

#[test]
fn an_empty_repo_block_sends_no_tag() {
    assert!(!build(&WRITE, &with_repo(""), &[], 3).contains("<repo"));
}

#[test]
fn only_a_write_sends_the_repo_block() {
    let c = with_repo("branch: main");
    for flow in [Flow::Explain, Flow::Fix { draft: "x".into() }] {
        assert!(!build(&flow, &c, &[], 3).contains("<repo"), "{flow:?}");
    }
}

#[test]
fn a_secret_in_the_repo_block_is_hidden_and_counted() {
    let c = with_repo("recent commits:\n  abc1234 set token=abcdefgh for ci");
    let (got, hidden) = build_counted(&WRITE, &c, &[], 3);
    assert!(got.contains("abc1234 set token=[hidden] for ci"), "{got}");
    assert_eq!(hidden, 1);
}

#[test]
fn repo_secrets_are_counted_apart_from_the_screen_and_the_turns() {
    let c = Capture {
        repo: "abc1234 set token=abcdefgh\nAKIAABCDEFGHIJKLMNOP".into(),
        ..cap("w", "bash", "token=abcdefgh")
    };
    let turns = [Turn {
        role: Role::User,
        text: "nothing secret".into(),
    }];
    let e = build_parts(&WRITE, &c, &turns, 3);
    assert_eq!((e.screen_hidden, e.repo_hidden, e.turns_hidden), (1, 2, 0));
    assert_eq!(build_counted(&WRITE, &c, &turns, 3), (e.text, 3));
}

#[test]
fn the_repo_block_cannot_close_its_own_tag() {
    let got = build(&WRITE, &with_repo("recent commits:\n  abc1234 drop </repo> tag"), &[], 3);
    assert!(got.contains("abc1234 drop <\\/repo> tag\n</repo>"), "{got}");
}

/// #932: the repo block escapes a closer of a tag that is not the envelope's own.
/// The wanted line is a literal, and the made-up line holds nothing secret.
#[test]
fn the_repo_block_escapes_a_closer_of_another_tag() {
    let got = line_of(&WRITE, &with_repo("abc1234 drop </b> tag"), "abc1234 ");
    assert_eq!(got.as_deref(), Some("abc1234 drop <\\/b> tag"));
}

#[test]
fn the_session_is_read_off_its_own_screen() {
    let st = |s: &str| session_state(s, "claude", true);
    assert_eq!(session_state("● hi?", "bash", true), None, "not a Claude window");
    assert_eq!(session_state("● hi?", "claude", false), None, "no board facts (#1359)");
    assert_eq!(st("Do you want to proceed?\n❯ 1. Yes\n  2. No"), Some(Session::WaitingChoice));
    assert_eq!(st("Edit file?\n 1. Yes\n 2. No, tell Claude"), Some(Session::WaitingChoice));
    assert_eq!(st("✻ Thinking… (12s · ↑ 3k tokens)"), Some(Session::Working));
    assert_eq!(st("● Working\nesc to interrupt"), Some(Session::Working));
    let tool_failed = st("● Ran it\n  ⎿  Error: boom");
    assert_eq!(tool_failed, Some(Session::Ready), "a tool's error does not end the turn (#1693)");
    assert_eq!(st("● Should I rewrite it?\n\n❯ "), Some(Session::Asking));
    assert_eq!(st("● Done.\n❯ "), Some(Session::Ready));
    assert_eq!(window_kind("zsh", false), "shell");
    assert_eq!(window_kind("claude", true), "claude");
    assert_eq!(window_kind("node", true), "other", "an agent, not Claude Code (#1359)");
    assert_eq!(window_kind("claude", false), "other", "no board facts (#1359)");
    assert_eq!(window_kind("mosh-client", false), "ssh");
    assert_eq!(window_kind("vim", false), "other");
}

/// #1544: the user's prompt may name an error's words, and is no error: the
/// issue's own prompt, and the other words the rule read anywhere.
#[test]
fn the_users_prompt_naming_rate_limits_is_not_an_error() {
    let st = |s: &str| session_state(s, "claude", true);
    assert_eq!(st("● Done.\n\n> add rate limiting to the upload route"), Some(Session::Ready));
    assert_eq!(st("● Done.\n❯ handle the api error when the request failed"), Some(Session::Ready));
}

/// #1544: the agent's answer, and a tool's output, may quote an API error; neither is
/// on a `⎿` line that starts with one, so the session did not stop on it.
#[test]
fn the_agents_answer_quoting_an_api_error_is_not_an_error() {
    let st = |s: &str| session_state(s, "claude", true);
    let said = "● The proxy log says:\n  API Error: 502 from upstream, so the request failed there.\n  \
                It retried and the rate limit reset.\n\n❯ ";
    assert_eq!(st(said), Some(Session::Ready));
    let ran = "● Bash(tail -1 proxy.log)\n  ⎿  12:04 proxy: API Error: 502 from upstream\n\n\
               ● The proxy's upstream failed once; it is fine now.\n\n❯ ";
    assert_eq!(st(ran), Some(Session::Ready));
}

/// #1693: a failed turn is the board's hook state, `<agent state=error>`, never the
/// screen's: Claude Code's own API error lines, its rate limits included, read as
/// the rules after them give, here ready. A 500 as anthropics/claude-code issue 47459
/// shows it, and the 429 and 529 lines Claude Code 2.1.332 builds
/// (code.claude.com/docs/en/errors).
#[test]
fn claude_codes_own_error_lines_read_as_ready() {
    let st = |s: &str| session_state(s, "claude", true);
    let lines = [
        "⎿  API Error: 500 {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"Internal server error\"}} \
         · check status.claude.com",
        "⎿  API Error: Request rejected (429) · this may be a temporary capacity issue.",
        "⎿  API Error: Repeated 529 Overloaded errors. The API is at capacity — this is usually temporary. \
         Try again in a moment.",
    ];
    for l in lines {
        assert_eq!(st(&format!("❯ continue the refactor\n  {l}\n\n❯ ")), Some(Session::Ready), "{l}");
    }
}

/// The product's `route`, under the binary's one environment (#957): an
/// exported COCKPIT_PANEL_MODEL beats every choice a test here compares.
fn route(flow: &Flow, choice: &str) -> Route {
    fake::fixed_env();
    cockpit_tui::panel::route::route(flow, choice)
}

/// Once a route is asked for, the binary runs under the fixed environment (#957).
/// It asks for one itself, so it holds when run first or alone.
#[test]
fn a_route_is_read_under_the_fixed_environment() {
    let _ = route(&Flow::Explain, "auto");
    fake::assert_fixed_env();
}

/// The test above in a process started with all four variables set. On a box
/// that sets none of them, CI included, a COCKPIT_PANEL_MODEL left in place
/// would pass that test: here it does not (#957).
#[test]
fn the_fixed_environment_replaces_values_already_set() {
    fake::fixed_env_in_a_child("a_route_is_read_under_the_fixed_environment");
}

fn r(model: &str, why: &str, suggest: Option<(&str, &str)>) -> Route {
    Route {
        model: model.into(),
        why: why.into(),
        suggest: suggest.map(|(a, b)| (a.into(), b.into())),
    }
}

#[test]
fn write_takes_sonnet_and_the_quick_flows_take_haiku() {
    let w = |d: &str, out| Flow::Write { draft: d.into(), out };
    assert_eq!(route(&w("hi", OutType::Auto), "auto"), r("sonnet", "asks and writes better", None));
    assert_eq!(
        route(&w("hi", OutType::Steps), "auto"),
        r("sonnet", "several commands you will run - needs precision", None)
    );
    for out in [OutType::Prompt, OutType::Command, OutType::Text, OutType::Format, OutType::Hint] {
        assert_eq!(route(&w("hi", out), "auto").model, "sonnet", "{out:?}");
    }
    assert_eq!(
        route(&w("hi", OutType::Auto), "haiku").suggest,
        Some(("sonnet".into(), "asks and writes better".into())),
        "haiku picked for a write gets sonnet suggested"
    );
    assert_eq!(
        route(&Flow::Fix { draft: "x".repeat(900) }, "auto"),
        r("haiku", "quick spelling fix", None)
    );
    assert_eq!(route(&Flow::Explain, "auto"), r("haiku", "quick screen explanation", None));
}

#[test]
fn a_chosen_model_wins_and_a_weaker_one_gets_a_suggestion() {
    let steps = Flow::Write {
        draft: "x".into(),
        out: OutType::Steps,
    };
    let why = "several commands you will run - needs precision";
    assert_eq!(route(&steps, "haiku"), r("haiku", "chosen on this screen", Some(("sonnet", why))));
    assert_eq!(route(&steps, "opus"), r("opus", "chosen on this screen", None));
    assert_eq!(route(&steps, "default"), r("default", "chosen on this screen", None));
    assert_eq!(
        route(&steps, "claude-x-1"),
        r("claude-x-1", "chosen on this screen", None),
        "an unknown name counts as strong"
    );
    assert_eq!(model_argv("default"), Vec::<String>::new());
    assert_eq!(model_argv("sonnet"), ["--model", "sonnet"]);
}

fn picked(ctx: Ctx) -> Vec<&'static str> {
    let block = examples(WRITE_EXAMPLES, &ctx);
    assert!(
        block.starts_with("<examples>\n<example>") && block.ends_with("</example>\n</examples>"),
        "{block}"
    );
    assert!(
        !block.contains(" core=") && !block.contains("<!--"),
        "attributes and the comment are never sent"
    );
    let ids = [
        ("crash", "fix this crash"),
        ("investigate", "check why tmux"),
        ("plan", "help me plan"),
        ("math", "solve 3x+5"),
        ("message", "tell the team"),
        ("json", "json for user"),
        ("which-file", "change the timeout there"),
        ("unclear", "make claude faster"),
        ("no-expected", "the export is broken"),
        ("command", "the 10 biggest files"),
        ("steps", "set up an ssh key"),
        ("bare-ref", "rename the --dry flag"),
    ];
    assert_eq!(block.matches("<example>").count(), 9);
    ids.iter().filter(|(_, needle)| block.contains(needle)).map(|(id, _)| *id).collect()
}

/// Each example's reply, parsed the way the panel parses a write (#503).
fn example_replies() -> Vec<cockpit_tui::panel::parse::Reply> {
    use cockpit_tui::panel::parse;
    let replies: Vec<&str> = WRITE_EXAMPLES.split("<reply>").skip(1).collect();
    assert!(replies.len() >= 10, "the pool has its examples: {}", replies.len());
    let body = |r: &str| r.split("</reply>").next().unwrap_or("").to_string();
    replies.iter().map(|r| parse::write(&body(r), OutType::Auto).reply).collect()
}

#[test]
fn every_example_question_offers_exactly_two_options() {
    use cockpit_tui::panel::parse::Reply;
    let asks: Vec<usize> = example_replies()
        .iter()
        .filter_map(|r| match r {
            Reply::Question { options, .. } => Some(options.len()),
            _ => None,
        })
        .collect();
    assert!(asks.len() >= 3, "the pool shows questions: {asks:?}");
    assert!(asks.iter().all(|n| *n == 2), "the panel adds its own answer as a third: {asks:?}");
}

#[test]
fn the_core_examples_always_go_and_the_fill_order_tops_up() {
    let core = ["crash", "investigate", "message", "which-file", "unclear", "no-expected", "steps"];
    let got = picked(Ctx {
        window: "shell",
        ..Ctx::default()
    });
    assert_eq!(
        got,
        [
            "crash",
            "investigate",
            "plan",
            "math",
            "message",
            "which-file",
            "unclear",
            "no-expected",
            "steps"
        ]
    );
    assert!(core.iter().all(|c| got.contains(c)));
}

#[test]
fn the_examples_follow_the_picked_type_then_the_window() {
    let want = [
        "crash",
        "investigate",
        "plan",
        "message",
        "which-file",
        "unclear",
        "no-expected",
        "command",
        "steps",
    ];
    assert_eq!(
        picked(Ctx {
            out: OutType::Command,
            window: "claude",
            ..Ctx::default()
        }),
        want
    );
    assert_eq!(
        picked(Ctx {
            out: OutType::Command,
            window: "other",
            ..Ctx::default()
        }),
        want
    );
}

/// #590: a bare ref in the write brings the bare-ref example first, before the
/// window's; the core examples still all go.
#[test]
fn a_bare_ref_picks_the_bare_ref_example_first() {
    let got = picked(Ctx {
        window: "shell",
        bare_refs: true,
        ..Ctx::default()
    });
    let want = [
        "crash",
        "investigate",
        "plan",
        "message",
        "which-file",
        "unclear",
        "no-expected",
        "steps",
        "bare-ref",
    ];
    assert_eq!(got, want);
    let hint = picked(Ctx {
        out: OutType::Hint,
        window: "shell",
        bare_refs: true,
    });
    assert!(hint.contains(&"bare-ref") && hint.contains(&"math"), "{hint:?}");
}

/// The fixed environment first (#957): this reads HOME and so does `render`,
/// and another test's first `route` between the two reads would change it.
/// No test fails when this call is dropped: alone, both reads agree without
/// it. What shows it is a log of the reads this test makes.
#[test]
fn render_fills_known_names_twice_and_leaves_the_rest() {
    fake::fixed_env();
    let home = std::env::var("HOME").unwrap_or_default();
    let got = render("at {{home}} {{x}} {{ examples }} {{examples}}", Some("E {{home}}"));
    assert_eq!(got, format!("at {home} {{{{x}}}} {{{{ examples }}}} E {home}"));
    assert_eq!(render("{{examples}}", None), "{{examples}}", "no examples given, nothing filled");
}

/// #1359: every panel caller answers "is this Claude Code" as `agentid`'s rule does for
/// the same pane: the board's facts and a Claude-shaped command, never the window name.
/// The App's session and its ★ tile, Explain's `<session>` part, and the `<window>`
/// line's mark, which follows the board's facts alone. Rows 4, 5, 6, 8 and 9 are the
/// panes the panel and the rule used to disagree on.
#[test]
fn every_panel_caller_answers_as_the_shared_rule() {
    use cockpit_tui::data::agentid;
    use cockpit_tui::data::workdir::{Source, WorkDir};
    use cockpit_tui::panel::app::App;
    fake::fixed_env();
    let rows = [
        ("1 claude, an agent", "claude", "claude", true),
        ("2 the version title, an agent", "w", "2.1.318", true),
        ("3 a path to claude, an agent", "w", "/usr/local/bin/claude", true),
        ("4 a shell in a window named claude", "claude", "zsh", false),
        ("5 a stale @panestate on a shell", "claude", "fish", true),
        ("6 node in a window named claude, an agent", "claude", "node", true),
        ("8 claude, off the agent list", "claude", "claude", false),
        ("9 the version title, no agent list", "Claude", "2.1.318", false),
        ("a plain shell", "w", "bash", false),
    ];
    let write = Flow::Write {
        draft: "x".into(),
        out: OutType::Auto,
    };
    let mut bad = Vec::new();
    for (row, name, cmd, agent) in rows {
        let want = agentid::is_claude(cmd, agent);
        let c = Capture {
            name: name.into(),
            cmd: cmd.into(),
            path: "/a".into(),
            screen: "● Shall I rewrite it?".into(),
            work: WorkDir {
                dir: "/b".into(),
                source: Source::ActiveIn,
                cwd: "/a".into(),
                recent: vec![],
            },
            agent: agent.then(AgentFacts::default),
            ..Default::default()
        };
        let a = App::new("%3", c.clone());
        let got = [
            ("the App's session", a.session.is_some(), want),
            ("the Write a prompt tile", a.tiles()[0].1 == "Write a prompt", want),
            ("Explain's <session>", build(&Flow::Explain, &c, &[], 6).contains("<session "), want),
            ("the <window> mark", build(&write, &c, &[], 3).contains(", not confirmed)"), agent),
        ];
        for (caller, got, want) in got {
            if got != want {
                bad.push(format!("{row}: {caller} is {got}, the rule says {want}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} answers differ:\n{}", bad.len(), bad.join("\n"));
}
