//! The CLI. It never mutates: it prints `<verb> <pane-id>` and a shell wrapper
//! runs it.
// main prints through cockpit_tui::out as the lib does, and each crate root takes its own deny
// (#2156, #2165).
#![deny(clippy::print_stdout)]
#![deny(clippy::print_stderr)]
use cockpit_tui::panel::{action, app, view};
use cockpit_tui::{board, data, fleet, out, theme};

/// Exit 1 with no stdout is no list, with why on stderr: no tmux, or a listing tmux cut at each
/// read (#2718). A wrapper can tell it from `[]`.
fn panes() -> Vec<data::Pane> {
    match data::list_panes() {
        Ok(ps) => ps,
        Err(why) => {
            out::err_line(format_args!("cockpit-tui: {why}"));
            std::process::exit(1);
        }
    }
}

const USAGE: &str = "cockpit-tui board [--select %N] [--said <file> | --failed <file>] | pick | files <dir> [--select <name>] [--hidden] [--ignored] [--filter <text>] | branch [-C <dir>] | info [--text|--json] %N | workdir [--source] %N | workdir --set <dir> %N | bar-branch %N | kill-menu pane %N|session $N <client> [<seen>] | kill-menu close %N <client> | pane <name> | name %N <name> | label %N | accounts [pick | start <name> %N | switch %N [--seen <account>:<claude>] [--yes[=text|=background]] | auto %N [limit] | auto-all <name> | add %N | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file> | claude] | sessions [--needs] [--current $N] | layouts [--resurrect continuum|resurrect] | panel %N [--resume <state> --last ok|failed:<why>|hidden|refused:<why> | --ask <file> <a> <b>] | panel-claude %N [<seen>] | view [--line N] [--] <file> | basket add %N <file> | ask-rules check|accept | msg send --launcher <path> --session <id> <to> <summary-file> <body-file> | msg read --session <id> <msg_id> | msg list --launcher <path> --session <id> | msg who | msg to <name> | layout save | layout list | layout plan <save>|latest | layout restore <save>|latest | resume running <id> | resume command <id> <folder> <pane> | panes <name>[,<name>...] | subs reconcile | poke | poll [--once] | state recount %N | state sweep [SEQ] | trace [%N|<session-id>] [--json|--otlp] | concede <line> | --rows | --json | --version | -h";

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Never lists a wake channel in @cockpit_board_wake: those are the board's.
fn panel(args: &[String]) {
    let (pane, start) = match cockpit_tui::panel::start_args(args) {
        Ok(p) => p,
        Err(e) => {
            out::err_line(format_args!("cockpit-tui: {e}\n{USAGE}"));
            std::process::exit(2);
        }
    };
    let pane = pane.as_str();
    let resume = match &start {
        cockpit_tui::panel::Start::Resume(f, last) => Some((f.as_str(), last.as_str())),
        _ => None,
    };
    // checked before the capture: a bad word is the user's to fix, not a pane problem
    let mode = std::env::var("COCKPIT_PANEL_MODE").ok();
    let tablet = match cockpit_tui::panel::tablet_mode(mode.as_deref(), cockpit_tui::panel::is_termux()) {
        Ok(t) => t,
        Err(e) => {
            out::err_line(format_args!("cockpit-tui: {e}"));
            std::process::exit(2);
        }
    };
    let mut a = match cockpit_tui::panel::open(pane) {
        Ok(a) => a,
        Err(why) => {
            out::err_line(format_args!("cockpit-tui: cannot capture pane {pane}: {why}"));
            std::process::exit(1);
        }
    };
    a.live = true;
    // Explain's what-changed list (#1000): one collector for the panel's life
    let collector = cockpit_tui::panel::changes::Collector::from_env();
    a.changes = Some(cockpit_tui::panel::look::Looks::new(collector));
    a.tablet = tablet;
    a.history = Some(cockpit_tui::panel::history::dir().ok_or_else(|| "no absolute XDG_STATE_HOME or HOME".into()));
    a.termux = cockpit_tui::panel::is_termux();
    a.click = std::env::var_os("COCKPIT_PANEL_CLICK").is_some_and(|v| v == "1");
    // other panes' hidden panels the wrapper dropped: their panes are gone
    if let Ok(gone) = std::env::var("COCKPIT_PANEL_DROPPED") {
        // counted, not named: a gone pane has no label, and its id tells a person nothing (#1407)
        match gone.split(' ').filter(|p| cockpit_tui::board::is_pane_id(p)).count() {
            0 => {}
            1 => a.say(app::Level::Info, "dropped a hidden panel whose pane is gone"),
            n => a.say(app::Level::Info, format!("dropped {n} hidden panels whose panes are gone")),
        }
    }
    if let Some((f, "hidden")) = resume {
        a.reopened = true;
        a.unhide_file(std::path::Path::new(f), unix_now());
    } else if let Some((f, last)) = resume
        && let Some(("refused", why)) = last.split_once(':')
    {
        // #2875: a send cockpit-panel refused, back on its text
        a.reopened = true;
        a.refused_file(std::path::Path::new(f), why, unix_now());
    } else if let Some((f, last)) = resume {
        a.reopened = true;
        match action::read_state(std::path::Path::new(f), pane) {
            Ok((cmd, r)) => a.resumed(cmd, r, last),
            Err(e) => {
                out::err_line(format_args!("cockpit-tui: cannot resume from {f}: {e}"));
                a.say(app::Level::Error, format!("could not reopen the steps: {e}"));
            }
        }
    }
    // cockpit-panel says when an ask opens with a panel already hidden on the pane
    a.hide_taken = std::env::var_os("COCKPIT_PANEL_HIDE_TAKEN").is_some_and(|v| v == "1");
    // the key cockpit-panel read from the binding noted `cockpit: panel` (#1121)
    if let Ok(k) = std::env::var("COCKPIT_PANEL_KEY") {
        a.set_panel_key(&k);
    }
    // the pane's prompt basket (#365 child 5): a send from Compose carries its refs
    a.basket_raw = cockpit_tui::basket::read_text(pane).unwrap_or_default();
    a.basket = cockpit_tui::basket::from_body(&a.basket_raw);
    a.claude = !a.basket.is_empty() && cockpit_tui::basket::is_claude(pane);
    // the viewer's `?` (#365): the lines are read here, as the viewer showed them
    if let cockpit_tui::panel::Start::Ask(f, l1, l2) = &start {
        match cockpit_tui::panel::ask::load(std::path::Path::new(f), *l1, *l2) {
            Ok(q) => a.ask_open(q),
            Err(e) => {
                a.view = app::View::Error {
                    line: format!("cannot ask about it: {e}"),
                    hint: None,
                }
            }
        }
    }
    if let Ok(own) = std::env::var("TMUX_PANE") {
        a.watch = cockpit_tui::push::watch_pane(pane.into(), own);
    }
    view::run(&mut a);
    // #2900: a hide or an action takes the draft with it, so a late hangup keeps nothing
    if a.hide || a.action.is_some() {
        action::keep_set(None);
    }
    if a.hide {
        let Some(f) = std::env::var_os("COCKPIT_ACTION").filter(|f| !f.is_empty()) else {
            out::err_line("cockpit-tui: hiding needs COCKPIT_ACTION to carry the state; it is lost");
            std::process::exit(1);
        };
        let kept = action::hide_body(&a, unix_now()).ok_or_else(|| "too much to keep".to_string());
        if let Err(e) = kept.and_then(|b| action::write_hidden(std::path::Path::new(&f), &b).map_err(|e| e.to_string())) {
            out::err_line(format_args!("cockpit-tui: cannot keep the hidden panel: {e}"));
            std::process::exit(1);
        }
        if let Some(w) = action::work(&a)
            && let Err(e) = action::write_text(std::path::Path::new(&f), &w.text())
        {
            out::err_line(format_args!("cockpit-tui: the hidden panel is kept with no text beside it: {e}"));
        }
        return;
    }
    // borrowed, as the view's body is read below for the .back file
    let Some(act) = a.action.as_ref() else { return keep_draft(&a) };
    // The text needs a file beside the action line; stdout has nowhere to put it.
    let Some(f) = std::env::var_os("COCKPIT_ACTION").filter(|f| !f.is_empty()) else {
        out::err_line(format_args!(
            "cockpit-tui: {} needs COCKPIT_ACTION to carry its text; nothing was sent",
            act.verb
        ));
        std::process::exit(1);
    };
    let f = std::path::Path::new(&f);
    if let Some(r) = &a.resume
        && let Err(e) = action::write_state(f, pane, &a.cap.cmd, r)
    {
        // the action still goes: only the way back to the steps is lost
        out::err_line(format_args!("cockpit-tui: cannot write the steps to resume: {e}"));
    }
    // before the action line: cockpit-panel clears the basket only when this says
    // the send carried it, and only after the paste lands
    if let Some(b) = &a.sent_basket
        && let Err(e) = action::write_basket(f, b)
    {
        out::err_line(format_args!("cockpit-tui: the basket will not be cleared after the send: {e}"));
    }
    // #2875: the view the send came from, for cockpit-panel to reopen on if it refuses the send
    match action::hide_body(&a, unix_now()) {
        Some(b) => {
            if let Err(e) = action::write_back(f, &b) {
                out::err_line(format_args!("cockpit-tui: a refused send could not come back: {e}"));
            }
        }
        None => out::err_line("cockpit-tui: a refused send could not come back: too much to keep"),
    }
    if let Err(e) = action::write_action(f, pane, &a.cap.cmd, act) {
        out::err_line(format_args!("cockpit-tui: cannot write the action: {e}"));
        // #2900: its text is kept as a draft, unless the same folder refuses that too
        if !act.text.is_empty() {
            action::keep_set(Some(action::Keep {
                path: f.to_path_buf(),
                body: None,
                text: act.text.clone(),
                words: String::new(),
            }));
            if let Some(Err(e)) = action::keep_once() {
                out::err_line(format_args!("cockpit-tui: the text could not be kept either, so it is lost: {e}"));
            }
        }
        std::process::exit(1);
    }
}

/// #2900: a panel leaving with no action (Esc at Home, q, ^C, a hangup) keeps its unsent draft for
/// cockpit-panel, once: the hangup watch may have written it already.
fn keep_draft(a: &app::App) {
    let Some(work) = action::work(a) else {
        return;
    };
    let Some(f) = std::env::var_os("COCKPIT_ACTION").filter(|f| !f.is_empty()) else {
        out::err_line("cockpit-tui: the draft is lost: COCKPIT_ACTION is unset");
        std::process::exit(1);
    };
    action::keep_set(Some(work.keep(f.into())));
    // exit 1, so cockpit-panel says the panel failed and points at this line
    if let Some(Err(e)) = action::keep_once() {
        out::err_line(format_args!("cockpit-tui: the draft could not be kept, so it is lost: {e}"));
        std::process::exit(1);
    }
}

/// The arguments after the program, each one UTF-8 (#1860), where `env::args` panics on one that
/// is not. Such an argument is refused here, before any subcommand runs, with exit 2 as a wrong one
/// is, but in one line with no usage (#2428): its place (1 for the first) and its bytes, which
/// `{:?}` escapes.
fn utf8_args() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .enumerate()
        .map(|(i, a)| {
            a.into_string().unwrap_or_else(|a| {
                out::err_line(format_args!("cockpit-tui: argument {} is not UTF-8: {:?}", i + 1, a.as_os_str()));
                std::process::exit(2);
            })
        })
        .collect()
}

fn main() {
    // first, so every panic from here on, on any thread, ends the process by SIGABRT, except a hook
    // plugin's, which the dispatcher catches (#2119)
    cockpit_tui::panics::install();
    // second, before any subcommand starts a child: an inherited SIG_IGN would fail every wait
    cockpit_tui::panics::sigchld_default();
    let args = utf8_args();
    let action: Option<board::Exit> = match args.first().map(String::as_str) {
        Some("board") => match board::opts(&args[1..]) {
            Ok(o) => board::run(&o),
            Err(e) => {
                out::err_line(format_args!("cockpit-tui: {e}\n{USAGE}"));
                std::process::exit(2);
            }
        },
        Some("info") => std::process::exit(cockpit_tui::info::main(&args[1..])),
        // #500: the board's work dir for one pane, for tmux-review and goto
        Some("workdir") => std::process::exit(fleet::workdir_main(&args[1..])),
        // #2467: the status bar's branch label, for the hooks
        Some("bar-branch") => std::process::exit(fleet::bar_branch_main(&args[1..])),
        // #2978: the menu's kill rows
        Some("kill-menu") => std::process::exit(cockpit_tui::killmenu::main(&args[1..])),
        // #1408: the one pane whose own @cockpit_role is the name
        Some("pane") => std::process::exit(fleet::pane_main(&args[1..])),
        // #3064: the menu's Name this pane
        Some("name") => std::process::exit(cockpit_tui::name::main(&args[1..])),
        // #1407: how a message names one pane, for the shell's label_ask
        Some("label") => std::process::exit(fleet::label_main(&args[1..])),
        // #1603: each listed account's newest reading, and how long a closed one stays closed
        Some("accounts") => std::process::exit(fleet::accounts_main(&args[1..])),
        // file browser (#363)
        Some("files") => std::process::exit(cockpit_tui::files::main(&args[1..])),
        Some("pick") => std::process::exit(cockpit_tui::pick::main(&args[1..])),
        // branch popup (#246)
        Some("branch") => std::process::exit(cockpit_tui::branch::main(&args[1..])),
        // sessions view (#245): writes its own action files, like panel
        Some("sessions") => std::process::exit(cockpit_tui::sessions::main(&args[1..])),
        Some("layouts") => std::process::exit(cockpit_tui::layouts::main(&args[1..])),
        // the markdown viewer (#283): prints `edit <line>` on stdout, as pick prints its key
        Some("view") => std::process::exit(cockpit_tui::mdview::main(&args[1..])),
        Some("basket") => std::process::exit(cockpit_tui::basket::main(&args[1..])),
        // the owner's auto-answer rules (#1508): check them, or accept the file as it is
        Some("ask-rules") => std::process::exit(cockpit_tui::ask::rules::main(&args[1..])),
        // one agent session's message to another (#1575)
        Some("msg") => std::process::exit(cockpit_tui::msg::main(&args[1..])),
        // the tmux layout's saves (#1691)
        Some("layout") => std::process::exit(cockpit_tui::layout::main(&args[1..])),
        // whether a session runs already, and the command that resumes it (#1691)
        Some("resume") => std::process::exit(cockpit_tui::resume::main(&args[1..])),
        // the one pane listing for the scripts, by named fields (#2718)
        Some("panes") => std::process::exit(cockpit_tui::panes::main(&args[1..])),
        // #2875: whether the pane still runs the claude the panel opened on
        Some("panel-claude") => std::process::exit(cockpit_tui::panel::claude_main(&args[1..])),
        Some("panel") => {
            panel(&args[1..]);
            None
        }
        Some("--rows") => {
            out::line(fleet::rows_text(&panes(), &theme::Theme::fixed()));
            None
        }
        Some("--json") => {
            out::line(fleet::rows_json(&panes()));
            None
        }
        Some("--version") => {
            out::line(concat!("cockpit-tui ", env!("CARGO_PKG_VERSION")));
            None
        }
        Some("git-flags") => std::process::exit(data::gitsafe::git_flags(&args[1..])),
        Some("diffstat") => std::process::exit(data::gitsafe::diffstat(&args[1..])),
        Some("nested-repos") => std::process::exit(data::gitsafe::nested_repos(&args[1..])),
        // the Claude Code hooks' verbs, for the thin entries in scripts/ (epic #1618)
        Some("hook") => std::process::exit(cockpit_tui::hook::main(&args[1..])),
        // the doctor's reconcile row, read through the store's private-folder rule (#1946)
        Some("subs") => std::process::exit(cockpit_tui::data::subagents::main(&args[1..])),
        // tmux's hooks wake the poller, cockpit-tui poll, at once (#2255)
        Some("poke") => std::process::exit(cockpit_tui::push::poke_main(&args[1..])),
        // the agent-view poller, one per server and Claude config dir (#174, #194, #2255)
        Some("poll") => std::process::exit(cockpit_tui::poll::poll_main(&args[1..])),
        // agent-state's recount and sweep: the bar's sums, written in process (#2112)
        Some("state") => std::process::exit(cockpit_tui::panestate::main(&args[1..])),
        // one session's hook trace, read and never written (#2119)
        Some("trace") => std::process::exit(cockpit_tui::hook::trace_main(&args[1..])),
        // review-gate --concede's write: the concession that ends the pane's next turn (#52, #2112)
        Some("concede") => std::process::exit(cockpit_tui::hook::concede_main(&args[1..])),
        Some("-h") | Some("--help") => {
            out::line(USAGE);
            None
        }
        other => {
            out::err_line(format_args!("cockpit-tui: unknown screen {}\n{USAGE}", other.unwrap_or("")));
            std::process::exit(2);
        }
    };
    // the board's q and --json/--rows end here with scans still running, and an exit runs no Drop (#2387)
    data::gitsafe::drop_in_flight(data::gitsafe::Caller::Thread);
    // ratatui draws to stdout, where $(...) would swallow the UI: use a file.
    // `.expect` goes first, so the wrapper never reads a line whose value is not there yet.
    if let Some(a) = action {
        match std::env::var("COCKPIT_ACTION") {
            Ok(f) if !f.is_empty() => {
                if let Some(e) = &a.expect
                    && let Err(err) = action::write_expect(std::path::Path::new(&f), e)
                {
                    out::err_line(format_args!(
                        "cockpit-tui: cannot write the expected value: {err}; nothing was sent"
                    ));
                    std::process::exit(1);
                }
                // #2671: so is `.yes`, what the confirm's yes covers, which the wrapper passes to
                // accounts switch or resume restart as their --yes flags (#2673)
                if let Some(words) = a.yes.as_deref()
                    && let Err(err) = action::write_yes(std::path::Path::new(&f), words)
                {
                    out::err_line(format_args!("cockpit-tui: cannot write the confirm's yes: {err}; nothing was sent"));
                    std::process::exit(1);
                }
                let _ = std::fs::write(f, format!("{}\n", a.line));
            }
            _ if a.expect.is_some() => {
                out::err_line(format_args!(
                    "cockpit-tui: {} needs COCKPIT_ACTION to carry its expected value; nothing was sent",
                    a.line
                ));
                std::process::exit(1);
            }
            _ => out::line(&a.line),
        }
    }
}
