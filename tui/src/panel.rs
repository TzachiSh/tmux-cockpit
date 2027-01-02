//! The type-panel port: capture, redaction, the prompt envelope, the `claude -p`
//! request, reply parsing, and the `cockpit-tui panel %N` screens.
pub mod action;
pub mod again;
pub mod agents;
pub mod app;
pub mod ask;
pub mod boxes;
pub mod capture;
pub mod changes;
pub mod commands;
pub mod envelope;
pub mod fill;
pub mod flow;
pub mod history;
pub mod input;
pub mod last;
pub mod look;
pub mod parse;
pub mod project;
pub mod prompts;
pub mod redact;
pub mod request;
pub mod reuse;
pub mod route;
pub mod save;
pub mod saved;
pub mod shelf;
pub mod stream;
pub mod template;
pub mod unfinished;
pub mod view;
pub mod words;

/// How `cockpit-tui panel %N` starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    Plain,
    /// `--resume <state> --last <how>`
    Resume(String, String),
    /// `--ask <file> <a> <b>` (#365): a question about lines `a` to `b` of the file
    Ask(String, u32, u32),
}

const START_USAGE: &str = concat!(
    "panel takes a pane id, then only --resume <state> --last <how>",
    " or --ask <file> <a> <b>"
);

/// A line number as the viewer prints it: digits, no leading zero, from 1.
fn line_no(s: &str) -> Option<u32> {
    let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits && !s.starts_with('0') && s.len() <= 9).then(|| s.parse().ok()).flatten()
}

/// The pane, then at most one way to start: `--resume <state> --last <how>`, or
/// `--ask <file> <a> <b>` with `1 <= a <= b`.
pub fn start_args(args: &[String]) -> Result<(String, Start), String> {
    let pane = args
        .first()
        .filter(|p| crate::board::is_pane_id(p))
        .ok_or("panel needs a pane id like %3")?;
    let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
    let start = match rest[..] {
        [] => Start::Plain,
        ["--resume", f, "--last", last] => Start::Resume(f.into(), last.into()),
        ["--ask", f, a, b] if !f.is_empty() => match (line_no(a), line_no(b)) {
            (Some(a), Some(b)) if a <= b => Start::Ask(f.into(), a, b),
            _ => {
                return Err(format!(
                    "--ask takes two line numbers, the first not past the second, not [{a} {b}]"
                ));
            }
        },
        _ => return Err(START_USAGE.into()),
    };
    Ok((pane.clone(), start))
}

/// The panel's open of `pane` (#2518): its [`capture::capture`] and the [`app::App`] made from
/// it, in one read pass, so an agent list tmux does not answer costs one call, however many of
/// their reads test it. `Err` is [`capture::capture`]'s why. A wrong time limit or model is said
/// at the first call, which is then not made.
pub fn open(pane: &str) -> Result<app::App, String> {
    let _pass = crate::data::ReadPass::begin();
    let cap = capture::capture(pane)?;
    let mut a = app::App::new(pane, cap);
    call_options(&mut a);
    Ok(a)
}

/// Sets `a`'s time limit and first model from `@cockpit_panel_timeout` and `@cockpit_panel_model`, each
/// judged apart, or why no call can be made.
fn call_options(a: &mut app::App) {
    let (limit, model) = ("@cockpit_panel_timeout", "@cockpit_panel_model");
    let now = match crate::data::global_options(&[limit, model]) {
        Ok(now) => now,
        Err(why) => return a.refused = Some(request::Fail::Unread(why)),
    };
    let no = |option, v| Some(request::Fail::Setting(crate::settings::no(option, v)));
    match app::first_model(&now[1]) {
        Some(m) => a.model = m,
        None => a.refused = no(model, &now[1]),
    }
    match request::time_limit(&now[0]) {
        Some(l) => a.limit = l,
        None => a.refused = no(limit, &now[0]),
    }
}

/// Android under Termux: TERMUX_VERSION is set, or PREFIX is Termux's own tree.
pub fn is_termux() -> bool {
    std::env::var_os("TERMUX_VERSION").is_some_and(|v| !v.is_empty()) || std::env::var("PREFIX").is_ok_and(|p| p.contains("com.termux"))
}

/// `COCKPIT_PANEL_MODE` (from `@cockpit_panel_form`, which gives a phone `tablet`) as tablet or not: `auto`
/// or unset is tablet under Termux. Any other word is refused, never guessed at.
pub fn tablet_mode(v: Option<&str>, termux: bool) -> Result<bool, String> {
    match v {
        None | Some("" | "auto") => Ok(termux),
        Some("pc") => Ok(false),
        Some("tablet") => Ok(true),
        Some(x) => Err(format!("COCKPIT_PANEL_MODE is {x:?}: use auto, pc or tablet")),
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Python's `\b` on the left: no word char right before `i`.
fn boundary_before(s: &str, i: usize) -> bool {
    !s[..i].chars().next_back().is_some_and(is_word)
}

fn boundary_at(s: &str, i: usize) -> bool {
    !s[i..].chars().next().is_some_and(is_word)
}

fn skip_ws(s: &str, i: usize) -> usize {
    i + s[i..].chars().take_while(|c| c.is_whitespace()).map(char::len_utf8).sum::<usize>()
}

/// ASCII case-insensitive `pat` at `i`, and the index past it; `?` in `pat`
/// stands for an optional `_` or `-`.
fn ci(s: &str, i: usize, pat: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut j = i;
    for p in pat.bytes() {
        if p == b'?' {
            if matches!(b.get(j), Some(b'_' | b'-')) {
                j += 1;
            }
        } else if b.get(j).is_some_and(|c| c.eq_ignore_ascii_case(&p)) {
            j += 1;
        } else {
            return None;
        }
    }
    Some(j)
}

/// #2875: `cockpit-tui panel-claude %N [<seen>]`, the panel's test of the claude it pastes into,
/// off one read of the pane: its process, `@cockpit_claude_pid` and `@cockpit_session`, read again
/// when tmux cut it. Without `seen`, as the panel opens: when the pane holds a session id and the
/// claude its hooks named still runs ([`alive`](crate::data::agents::alive)) and is in front of its terminal ([`in_front`](crate::data::in_front)), it prints `<that name> <claude id>`
/// ([`claude_id_of`](crate::data::claude_id_of)), else nothing, and the panel keeps its checks of
/// the command and the folder. With `seen`, that line, at the send: exit 0
/// when the pane runs the same claude in the same session and that claude is in front of its
/// terminal ([`in_front`](crate::data::in_front)), whatever its folder now, else 1 with why: a new
/// session of the same claude, as `/clear` starts, another claude, or another program in front.
/// 4 for a pane that is gone, 3 when tmux did not answer the read, with why on stderr, 2 for a
/// usage error.
pub fn claude_main(args: &[String]) -> i32 {
    let (pane, seen) = match args {
        [p] => (p, None),
        [p, s] => (p, Some(s.as_str())),
        _ => return claude_usage(),
    };
    if !crate::board::is_pane_id(pane) {
        return claude_usage();
    }
    let unread = |why: &str| {
        crate::out::err_line(format_args!(
            "cockpit-tui: panel-claude: tmux did not say which claude {pane} runs: {why}"
        ));
        3
    };
    let (pid, named, sess) = match claude_read(pane) {
        Ok(Some(r)) => r,
        Ok(None) => return 4,
        Err(said) => return unread(&said),
    };
    let (named, now) = (named.as_str(), claude_line(&pid, &named, &sess));
    let claude = crate::data::agents::split_key(named).map_or("", |(p, _)| p);
    let Some(seen) = seen else {
        // a panel opened over a program in front of a stopped claude is for that program, so it
        // takes the old checks
        let line = now.filter(|_| crate::data::in_front(claude) == Some(true));
        crate::out::line(line.as_deref().unwrap_or(""));
        return 0;
    };
    if now.as_deref() == Some(seen) {
        // the same claude, but text pasted while another program is in front would go there. A
        // hook or an MCP server may take the terminal for an instant, so it is asked again
        // within half a second before the refusal.
        let mut front = crate::data::in_front(claude);
        for _ in 0..3 {
            if front != Some(false) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            front = crate::data::in_front(claude);
        }
        return match front {
            Some(true) => 0,
            Some(false) => {
                crate::out::line("another program is in front of its Claude, as a shell after ^Z or a program that Claude opened");
                1
            }
            None => {
                crate::out::line(
                    "its Claude's process cannot be read or has no terminal of its own, so cockpit cannot tell what is in front of it",
                );
                1
            }
        };
    }
    let was = seen.split_once(' ').map_or(seen, |(n, _)| n);
    crate::out::line(if now.is_some() && was == named {
        "its Claude started a new session since this was written, as /clear does"
    } else {
        "it no longer runs the Claude its hooks named when this was written"
    });
    1
}

/// One read of `pane`: its process, the claude its hooks named and its conversation. None for a pane that is gone.
pub(crate) fn claude_read(pane: &str) -> Result<Option<(String, String, String)>, String> {
    let fields = "#{pane_pid}\u{1f}#{@cockpit_claude_pid}\u{1f}#{@cockpit_session}";
    let Some(read) = crate::layout::pane_read("panel read", pane, fields)? else {
        return Ok(None);
    };
    let mut f = read.split('\u{1f}').map(String::from);
    match (f.next(), f.next(), f.next(), f.next()) {
        (Some(pid), Some(named), Some(sess), None) => Ok(Some((pid, named, sess))),
        _ => Err("its answer does not hold three fields".into()),
    }
}

/// The panel's line for the claude of a pane, as [`claude_read`] gives its parts: none unless it runs a conversation.
pub(crate) fn claude_line(pid: &str, named: &str, sess: &str) -> Option<String> {
    (crate::board::is_session_id(sess) && crate::data::agents::alive(named))
        .then(|| format!("{named} {}", crate::data::claude_id_of(pid, sess)))
}

fn claude_usage() -> i32 {
    crate::out::err_line("usage: cockpit-tui panel-claude %N [<seen>]");
    2
}

/// `cockpit-tui panel-typed %N`: exit 1 when that pane runs a claude whose box holds words that nobody sent
/// ([`last::typed`]), which an Enter would send along, else 0. 4 for a pane that is gone, 3 when tmux did not answer, 2 for a
/// usage error.
pub fn typed_main(args: &[String]) -> i32 {
    let pane = match args {
        [p] if crate::board::is_pane_id(p) => p,
        _ => {
            crate::out::err_line("usage: cockpit-tui panel-typed %N");
            return 2;
        }
    };
    let read = match crate::layout::pane_read("panel read", pane, "#{pane_current_command}\u{1f}#{@cockpit_claude_pid}") {
        Ok(Some(r)) => r,
        Ok(None) => return 4,
        Err(_) => return 3,
    };
    // by its name, or as its hooks named it, for one that a wrapper started
    let (cmd, named) = read.split_once('\u{1f}').unwrap_or((&read, ""));
    let hooked = || crate::data::named_front(named).is_ok();
    if !crate::data::agentid::claude_cmd(cmd) && !hooked() {
        return 0;
    }
    match capture::colored(pane) {
        Some(screen) => i32::from(last::typed(&screen)),
        None => 3,
    }
}
