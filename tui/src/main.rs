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

const USAGE: &str = "cockpit-tui board [--select %N] [--said <file> | --failed <file>] | pick [--title <text>] [--fact <text>] [--header <text>] [--preview <file>] [--copy] | choose <title> <kind> <fact> <question> <lost> <word for esc> <key> <answer> <note> [<key> <answer> <note>]... | border <name> [<place>] | files <dir> [--select <name>] [--hidden] [--ignored] [--filter <text>] | branch [-C <dir>] | info [--text|--json] %N | popup-size <screen> <target> <columns> <rows> [<sessions>] | workdir [--source] %N | workdir --set <dir> %N | review-name %N [<root>] | bar-branch %N | kill-menu pane %N|session $N <client> [<seen>] | kill-menu close %N <client> | pane <name> | name %N <name> | name --own <Name> <description> [<number>...] | label [--row] %N | accounts [pick | start <name> %N | switch %N [--seen <account>:<claude>] [--yes[=conversation|=dropped|=text|=background]...] | auto %N [limit] | auto-all <name> | add %N [<name>] | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file> [<name>] | closed <name> <seconds>|unknown <org>|- | whose <name> <org>|- | claude [%N]] | sessions [--needs] [--current $N] | layouts [--resurrect continuum|resurrect] | used %N | panel %N [--resume <state> --last ok:<verb>|pasted:<why>|failed:<why>|kept|refused:<why> | --ask <file> <a> <b>] | panel-claude %N [<seen>] | panel-kept %N | panel-typed %N | message-arrived %N <ms> | view [--line N] [--] <file> | basket add %N <file> | ask-rules check|accept | msg send --session <id> <to> <summary> | msg read --session <id> <msg_id> | msg list --session <id> | msg who | msg call|back|full --session <id> | msg seen --session <id> <msg_id> | msg told|heard --session <id> <msg_id>... | layout save [--auto event|--auto timer|--auto exit] | layout list | layout last | layout every <@cockpit_layout_interval> | layout pinned | layout plan <save>|latest | layout restore <save>|latest | settings [screen | check | load | set [--shown] <option> <value> | reset [<option>...] | export <file> | import <file>] | resume running <id> | resume command <id> <folder> <pane> [--yes=sandbox] | resume restart %N [--seen <pid>/<session-id>/<claude pid>:<start>] [--yes[=text|=background|=dropped]...] | panes <name>[,<name>...] | subs reconcile | poke | poll [--once] | state recount %N | state sweep [SEQ] | state running|needs-input|error|done|off|interrupted|input-ended|typed|turn-start|auto|retry %N | trace [%N|<session-id>] [--json|--otlp] | concede <line> | --rows | --json | --version | -h";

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
    let touch = match cockpit_tui::panel::tablet_mode(mode.as_deref(), cockpit_tui::panel::is_termux()) {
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
    a.touch = touch;
    a.templates = cockpit_tui::panel::template::dir();
    a.history = Some(cockpit_tui::panel::history::dir().ok_or_else(|| "no absolute XDG_STATE_HOME or HOME".into()));
    a.termux = cockpit_tui::panel::is_termux();
    a.beside = ["COCKPIT_PANEL_WD", "COCKPIT_PANEL_CLAUDE"].map(|k| std::env::var(k).unwrap_or_default());
    // cockpit-panel says when an ask opens with a panel already hidden on the pane
    a.hide_taken = std::env::var_os("COCKPIT_PANEL_HIDE_TAKEN").is_some_and(|v| v == "1");
    // The pane's kept file, which this panel writes from here on (#3428). An ask beside a hidden panel has none.
    // Named before the file is read: only a panel that took its work in may write it (panel/save.rs)
    let kept = std::env::var_os("COCKPIT_PANEL_KEPT").filter(|f| !f.is_empty() && !a.hide_taken);
    a.kept_file = kept.map(std::path::PathBuf::from);
    if let Some(to) = &a.kept_file {
        cockpit_tui::panel::save::open(to);
    }
    if let Some((f, "kept")) = resume {
        a.reopened = true;
        let held = std::env::var_os("COCKPIT_ACTION").unwrap_or_default();
        a.unhide_file(std::path::Path::new(f), unix_now(), std::path::Path::new(&held));
    } else if let Some((f, last)) = resume {
        a.reopened = true;
        let held = std::env::var_os("COCKPIT_ACTION").unwrap_or_default();
        let (back, held) = (std::path::Path::new(f), std::path::Path::new(&held));
        match last.split_once(':') {
            // #2875: a send cockpit-panel refused, back on its text
            Some(("refused", why)) => a.refused_file(back, why, unix_now(), held),
            _ => a.resumed(back, last, unix_now(), held),
        }
    }
    // the pane's prompt basket (#365 child 5): a send from Compose carries its refs
    a.basket_raw = cockpit_tui::basket::read_text(pane).unwrap_or_default();
    a.basket = cockpit_tui::basket::from_body(&a.basket_raw);
    a.claude = !a.basket.is_empty() && cockpit_tui::basket::is_claude(pane);
    // the viewer's `c` (#365): the lines are read here, as the viewer showed them
    if let cockpit_tui::panel::Start::Ask(f, l1, l2) = &start {
        match cockpit_tui::panel::ask::load(std::path::Path::new(f), *l1, *l2) {
            Ok(q) => a.ask_open(q),
            Err(e) => {
                a.view = app::View::Error {
                    line: format!("cannot ask about it: {e}"),
                    hint: None,
                    cure: app::Cure::Elsewhere,
                }
            }
        }
    }
    if let Ok(gone) = std::env::var("COCKPIT_PANEL_DROPPED") {
        a.gone_panes(&gone);
    }
    if let Ok(own) = std::env::var("TMUX_PANE") {
        a.watch = cockpit_tui::push::watch_pane(pane.into(), own.clone());
        a.own = a.watch.is_some().then_some(own);
        a.named = a.watch.is_some() && cockpit_tui::chrome::named();
    }
    if !view::run(&mut a) {
        keep_draft(&a);
    }
}

/// #2900: a panel that leaves with no action (Esc in the box, ^C, a hangup) keeps all that it holds for the
/// next one, through cockpit-panel, once: the hangup watch may have written it already.
fn keep_draft(a: &app::App) {
    let f = std::env::var_os("COCKPIT_ACTION").filter(|f| !f.is_empty());
    let Some(keep) = action::Keep::of(a, f.clone().unwrap_or_default().into()) else {
        action::keep_none();
        return;
    };
    if f.is_none() {
        out::err_line("cockpit-tui: the draft is lost: COCKPIT_ACTION is unset");
        std::process::exit(1);
    }
    action::keep_set(Some(keep));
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
        // #3238: the size of a popup, asked before it opens
        Some("popup-size") => std::process::exit(cockpit_tui::fit::main(&args[1..])),
        // #3238: a script's name for the popup around it
        Some("border") => std::process::exit(cockpit_tui::chrome::border(&args[1..])),
        // #3238: a script's question, as rows
        Some("choose") => std::process::exit(cockpit_tui::choose::main(&args[1..])),
        Some("info") => std::process::exit(cockpit_tui::info::main(&args[1..])),
        // #500: the board's work dir for one pane, for tmux-review and goto
        Some("workdir") => std::process::exit(fleet::workdir_main(&args[1..])),
        // #3357: what names a pane's review across servers, for tmux-review
        Some("review-name") => std::process::exit(cockpit_tui::data::info::review_name_main(&args[1..])),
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
        // the skills and MCP servers a pane's session used (#3238)
        Some("used") => std::process::exit(cockpit_tui::used_list::main(&args[1..])),
        // the markdown viewer (#283): prints `edit <line>` on stdout, as pick prints its key
        Some("view") => std::process::exit(cockpit_tui::mdview::main(&args[1..])),
        Some("basket") => std::process::exit(cockpit_tui::basket::main(&args[1..])),
        // the owner's auto-answer rules (#1508): check them, or accept the file as it is
        Some("ask-rules") => std::process::exit(cockpit_tui::ask::rules::main(&args[1..])),
        // one agent session's message to another (#1575)
        Some("msg") => std::process::exit(cockpit_tui::msg::main(&args[1..])),
        // the tmux layout's saves (#1691)
        Some("layout") => std::process::exit(cockpit_tui::layout::main(&args[1..])),
        // every setting, its default and its value now (#3119)
        Some("settings") => std::process::exit(cockpit_tui::settings::main(&args[1..])),
        // whether a session runs already, and the command that resumes it (#1691)
        Some("resume") => std::process::exit(cockpit_tui::resume::main(&args[1..])),
        // the one pane listing for the scripts, by named fields (#2718)
        Some("panes") => std::process::exit(cockpit_tui::panes::main(&args[1..])),
        // #3428: the server's part of a kept file's name, after the words of a server that is gone found their pane
        Some("panel-kept") => std::process::exit(cockpit_tui::kept::main(&args[1..])),
        // #2875: whether the pane still runs the claude the panel opened on
        Some("panel-claude") => std::process::exit(cockpit_tui::panel::claude_main(&args[1..])),
        // whether the pane's claude has a message in its transcript
        Some("message-arrived") => std::process::exit(cockpit_tui::board::message::arrived_main(&args[1..])),
        // whether words that nobody sent stand in the box of the pane's claude
        Some("panel-typed") => std::process::exit(cockpit_tui::panel::typed_main(&args[1..])),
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
                if let Some(p) = a.next.as_deref()
                    && let Err(err) = action::write_next(std::path::Path::new(&f), p)
                {
                    out::err_line(format_args!(
                        "cockpit-tui: cannot write the agent to come back to: {err}; nothing was sent"
                    ));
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
