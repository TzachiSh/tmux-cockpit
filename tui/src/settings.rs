//! Every setting of cockpit in one table (#3119): its option, a plain name, its group, what it does, the
//! allowed values, the default, when a change counts and whether a screen may change it. `cockpit-tui
//! settings` prints it with the values now. docs/reference/cli.md, "settings".
//!
//! An option that cockpit writes itself is state, and is not here. The defaults that bash uses stay in
//! `cockpit.tmux` and `scripts/lib`, so a load needs no binary, and a test below holds the two together.
use std::fmt::{self, Display};

/// When a changed value counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// tmux draws with it, so with the next redraw.
    Now,
    /// At the next load of the plugin, as the reload key makes one.
    Reload,
    /// tmux draws with it and the screens too, and a screen reads it once, as it opens.
    Drawn,
    /// Without a reload, the next time this happens.
    Next(&'static str),
}

/// Whether a screen may change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Free,
    /// Once the whole new value was shown, as cockpit runs it as a command.
    AfterShowing,
    /// Only shown: it picks what is downloaded.
    Never,
}

/// One setting: a global tmux option.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    pub option: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub about: &'static str,
    /// The allowed values, in words.
    pub allowed: &'static str,
    /// Empty when unset has a meaning that no value has, which `about` says.
    pub default: &'static str,
    pub when: When,
    pub change: Change,
}

const KEYS: &str = "Keys";
const LOOK: &str = "Bar and look";
const WINDOWS: &str = "Popups and files";
const PANEL: &str = "Panel";
const ACCOUNTS: &str = "Accounts";
const LAYOUTS: &str = "Layout saves";
const BACKGROUND: &str = "Hooks and background";
const DOWNLOAD: &str = "Download";
const COLOURS: &str = "Colours";

const ON_OFF: &str = "on or off";
const COUNT: &str = "a whole number from 1";
const SHARE: &str = "a whole number from 0 to 100";
const SWITCH: &str = "on, off or observe";
const SIZE: &str = "columns or rows, as 100, or a share, as 70%";
const OPEN: When = When::Next("popup");
const SCREEN: When = When::Next("opening of a screen");
const HOOK: When = When::Next("hook call");

const fn key(option: &'static str, name: &'static str, about: &'static str, default: &'static str) -> Setting {
    let allowed = "a tmux key name, or off";
    row(option, name, about, allowed, default, When::Reload).of(KEYS)
}

const fn colour(option: &'static str, name: &'static str, about: &'static str, default: &'static str, when: When) -> Setting {
    row(option, name, about, "#rrggbb", default, when).of(COLOURS)
}

const fn row(
    option: &'static str,
    name: &'static str,
    about: &'static str,
    allowed: &'static str,
    default: &'static str,
    when: When,
) -> Setting {
    Setting {
        option,
        name,
        group: "",
        about,
        allowed,
        default,
        when,
        change: Change::Free,
    }
}

impl Setting {
    const fn of(self, group: &'static str) -> Setting {
        Setting { group, ..self }
    }

    const fn change(self, change: Change) -> Setting {
        Setting { change, ..self }
    }
}

/// Each setting, a group's together, in the order they are shown.
#[rustfmt::skip]
pub const ALL: [Setting; 67] = [
    key("@cockpit_menu_key", "Menu", "Opens cockpit's menu.", "a"),
    key("@cockpit_board_key", "Board", "Opens the board.", "w"),
    key("@cockpit_panel_key", "Panel", "Opens the panel on the pane.", "f"),
    key("@cockpit_sessions_key", "Sessions", "Opens the list of sessions.", "s"),
    key("@cockpit_jump_key", "Jump", "Goes to the next pane that waits for you, or that has a review to send or to read.", "u"),
    key("@cockpit_review_key", "Board, second key", "Opens the board too. There r reviews an agent's changes.", "r"),
    key("@cockpit_info_key", "Info", "Opens the info screen of the pane.", "i"),
    key("@cockpit_start_key", "Accounts", "Opens the accounts, where you start Claude on one of them.", "y"),
    key("@cockpit_move_key", "Move the window", "Moves the window to another session, or to a new one.", "M"),
    key("@cockpit_fullscreen_key", "Full screen", "Hides the bar and the borders of the session, and shows them again.", "e"),
    key("@cockpit_reload_key", "Reload", "Loads the tmux config and cockpit again.", "R"),

    row("@cockpit_statusbar", "Cockpit's bar", "Cockpit's status bar, borders and window names. Off gives you back your own.", ON_OFF, "on", When::Reload).of(LOOK),
    row("@cockpit_touch", "Touch", "Bigger places to tap on the bar and the borders, and lists of the full width. Auto is on a terminal under 100 columns.", "on, off or auto", "auto", When::Now).of(LOOK),
    row("@cockpit_icons", "Icons on the borders", "The signs of the menu and the branch on a pane's border.", "unicode, ascii or nerd", "unicode", When::Now).of(LOOK),
    row("@cockpit_glyphs", "Icons on the screens", "The signs and borders of the board, the panel and the popups.", "unicode, ascii or nerd", "unicode", SCREEN).of(LOOK),
    row("@cockpit_agents", "Agents", "The commands that count as an agent.", "^(a|b|c)$, each a command's name", "^(claude|codex|aider|cursor|opencode|gemini|crush)$", When::Reload).of(LOOK),

    row("@cockpit_popup_width", "Popup width", "How wide a popup is. The sessions, layouts and accounts fit their size to the screen, and this is their most. The board has a width of its own.", SIZE, "70%", OPEN).of(WINDOWS),
    row("@cockpit_popup_height", "Popup height", "How high a popup is. The sessions, layouts and accounts fit their size to the rows, and this is their most.", SIZE, "70%", OPEN).of(WINDOWS),
    row("@cockpit_board_window", "Board in a window", "Opens the board of the board key in a window, not in a popup.", ON_OFF, "off", When::Reload).of(WINDOWS),
    row("@cockpit_board_return", "Back to the board", "Brings the board back after an action that left it. Off, only a refused action does.", ON_OFF, "on", When::Next("action")).of(WINDOWS),
    row("@cockpit_review_window", "Board, second key, in a window", "Opens the board of the second key in a window, not in a popup.", ON_OFF, "off", When::Reload).of(WINDOWS),
    row("@cockpit_md_view", "Cockpit's viewer", "Shows a clicked markdown file, and any file you view in the file browser, in cockpit's viewer. Off opens it in the editor.", ON_OFF, "on", When::Next("click")).of(WINDOWS),
    row("@cockpit_editor", "Editor", "The command that opens a file. Unset, it is VS Code when it is installed, else $VISUAL, else $EDITOR.", "a shell command, run as it is written", "", When::Next("file")).of(WINDOWS).change(Change::AfterShowing),

    row("@cockpit_panel_mode", "Panel layout", "Pc has keys, tablet has places to tap. Auto is tablet under Termux.", "auto, pc or tablet", "auto", When::Reload).of(PANEL),
    row("@cockpit_panel_effort", "Panel effort", "How hard the panel's Claude thinks. More costs more. With low, an explanation reads no files.", "low, medium, high, xhigh or max", "medium", When::Next("panel")).of(PANEL),
    row("@cockpit_panel_history_keep", "Prompts kept", "How many of the newest written prompts the panel keeps, beside the pinned ones. A lower number deletes the oldest.", COUNT, "50", When::Next("panel")).of(PANEL),

    row("@cockpit_switch", "Switch accounts", "Who moves a pane to another account when its own is at its limit. Key is you, with m on the board. Auto is cockpit, at the end of a turn.", "key or auto", "key", When::Next("end of a turn")).of(ACCOUNTS),
    row("@cockpit_pool", "Accounts to switch to", "The accounts a switch may use, the first one first. Unset, no pane is switched.", "names of accounts, with spaces between", "", When::Next("switch")).of(ACCOUNTS),
    row("@cockpit_warn_5h", "Warn at, 5 hours", "The board and the accounts warn when this percent of the 5-hour limit is left, or less.", SHARE, "10", When::Next("opening of the board or the accounts")).of(ACCOUNTS),
    row("@cockpit_warn_7d", "Warn at, week", "The board and the accounts warn when this percent of the weekly limit is left, or less.", SHARE, "3", When::Next("opening of the board or the accounts")).of(ACCOUNTS),

    row("@cockpit_layout_interval", "Save every", "The minutes between two timed saves of the layout.", "1 to 999999, or off", "15", When::Next("check of the poller")).of(LAYOUTS),
    row("@cockpit_layout_keep", "Saves kept", "How many of the newest layout saves stay. Of the older ones, one an hour for a day and one a day for a week stay too. A lower number deletes the others.", COUNT, "50", When::Next("save")).of(LAYOUTS),

    row("@cockpit_bg_poll", "Background check", "The seconds between two looks at background agents. Off also stops the timed layout saves. After off, a number counts once a pane closes or at a reload.", "a whole number from 1, or off", "10", When::Next("check of the poller")).of(BACKGROUND),
    row("@cockpit_rewake_cap", "Goal turns", "How many times in a row the end of a turn may send Claude on, as an active goal does. 0 is no limit. It needs the review hook.", "a whole number of up to 9 digits", "10", When::Next("end of a turn")).of(BACKGROUND),
    row("@cockpit_trace", "Hook trace", "Which hook calls leave a line in the trace. Errors is only the calls that went wrong.", "on, off or errors", "errors", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_pane-state", "Hook: state", "Writes what each agent does. Off, each pane keeps the state it has.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_session", "Hook: session", "Keeps each pane's session, folder and transcript, and gives Claude cockpit's note at a start.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_subagent-log", "Hook: subagents", "Keeps the list of a session's subagents, which the board shows.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_wake", "Hook: wake", "Starts the next look at background agents at once when a session starts, takes a prompt or stops.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_review-gate", "Hook: review", "Hands a waiting review to Claude at the end of a turn, marks changes to review with ◆, and holds the limit of goal turns. Off does none of these.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_writes", "Hook: files", "Keeps the list of files a session wrote, so that ◆ leaves out the files of another session.", SWITCH, "on", HOOK).of(BACKGROUND),

    row("@cockpit_tui_fetch", "Download at a load", "At each load, downloads cockpit's program when it is missing, old or not the chosen version. When no download fits, it builds it.", ON_OFF, "off", When::Reload).of(DOWNLOAD).change(Change::Never),
    row("@cockpit_tui_version", "Version to download", "The release to download. Unset, it is the one this cockpit needs.", "a release tag", "", When::Next("download")).of(DOWNLOAD).change(Change::Never),

    colour("@thm_bg", "Background", "Behind the bar.", "#16181d", When::Now),
    colour("@thm_fg", "Text", "Text.", "#e6e4df", When::Drawn),
    colour("@thm_surface", "Raised", "The current tab, menus and popups.", "#2a2f3a", When::Now),
    colour("@thm_dim", "Quiet text", "Other tabs, the path, idle, and quiet text on a screen.", "#9097a3", When::Drawn),
    colour("@thm_accent", "Accent", "The session's name, the branch, the active border, and keys on a screen.", "#6cb6ff", When::Drawn),
    colour("@thm_needs", "Needs you", "An agent that waits for you.", "#ff5f6d", When::Drawn),
    colour("@thm_error", "Error", "An agent that failed.", "#ff9e3d", When::Drawn),
    colour("@thm_running", "Running", "An agent that works.", "#e6c84f", When::Drawn),
    colour("@thm_done", "Done", "An agent that is done.", "#5fd38d", When::Drawn),
    colour("@thm_review", "Review", "A review that waits.", "#5fd3d3", When::Drawn),
    colour("@thm_sel", "Selected row", "Behind the selected row of a list.", "#3a4252", SCREEN),
    colour("@thm_faint", "Lines", "Frames and lines, never text.", "#717885", SCREEN),
    colour("@thm_bg_light", "Background, light", "The same on a light terminal.", "#f7f7f5", When::Now),
    colour("@thm_fg_light", "Text, light", "The same on a light terminal.", "#1b1e24", When::Drawn),
    colour("@thm_surface_light", "Raised, light", "The same on a light terminal.", "#e1e5ec", When::Now),
    colour("@thm_dim_light", "Quiet text, light", "The same on a light terminal.", "#5c626c", When::Drawn),
    colour("@thm_accent_light", "Accent, light", "The same on a light terminal.", "#0a5fc2", When::Drawn),
    colour("@thm_needs_light", "Needs you, light", "The same on a light terminal.", "#c4122f", When::Drawn),
    colour("@thm_error_light", "Error, light", "The same on a light terminal.", "#9a4c00", When::Drawn),
    colour("@thm_running_light", "Running, light", "The same on a light terminal.", "#806200", When::Drawn),
    colour("@thm_done_light", "Done, light", "The same on a light terminal.", "#1d7439", When::Drawn),
    colour("@thm_review_light", "Review, light", "The same on a light terminal.", "#00737a", When::Drawn),
    colour("@thm_sel_light", "Selected row, light", "The same on a light terminal.", "#c8d1df", SCREEN),
    colour("@thm_faint_light", "Lines, light", "The same on a light terminal.", "#7c828c", SCREEN),
];

/// The default of `option`, empty for one that is no setting.
pub fn default(option: &str) -> &'static str {
    ALL.iter().find(|s| s.option == option).map_or("", |s| s.default)
}

impl Display for When {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            When::Now => f.write_str("at once"),
            When::Reload => f.write_str("after a reload"),
            When::Drawn => f.write_str("at once on the bar, and on a screen when it opens again"),
            When::Next(what) => write!(f, "at the next {what}"),
        }
    }
}

/// A value as it is shown: the user's text, with no control character, no secret the panel would leave out, and no
/// name and password of an address.
fn safe(v: &str) -> String {
    let (text, _) = crate::panel::redact::redact_clean(&crate::pick::clean(v));
    let mut parts = text.split("://");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let host = p.find(|c: char| c == '/' || c.is_whitespace()).unwrap_or(p.len());
        let p = p[..host].rfind('@').map_or(p.to_string(), |at| format!("[hidden]{}", &p[at..]));
        out.push_str("://");
        out.push_str(&p);
    }
    out
}

/// The table as `cockpit-tui settings` prints it, `now` each setting's value as tmux has it, in the order of
/// [`ALL`], empty when unset. A `*` marks a value that is not the default. A value is the user's text, so it is
/// drawn as [`safe`] leaves it.
fn text(now: &[String]) -> String {
    let mut out = String::new();
    let mut group = "";
    for (s, now) in ALL.iter().zip(now) {
        if s.group != group {
            let gap = if group.is_empty() { "" } else { "\n" };
            out.push_str(&format!("{gap}{}\n", s.group));
            group = s.group;
        }
        let or_unset = |v: &str| if v.is_empty() { "unset".to_string() } else { safe(v) };
        let changed = !now.is_empty() && now != s.default;
        let (mark, was) = match changed {
            true => ("*", format!(" (default {})", or_unset(s.default))),
            false => (" ", String::new()),
        };
        let value = or_unset(if changed { now } else { s.default });
        let change = match s.change {
            Change::Free => "",
            Change::AfterShowing => " A screen changes it only after it showed the whole command.",
            Change::Never => " Only shown on a screen.",
        };
        out.push_str(&format!(
            "{mark} {}: {value}{was}\n    {}\n    {} Allowed: {}. A change counts {}.{change}\n",
            s.name, s.option, s.about, s.allowed, s.when
        ));
    }
    out
}

/// `cockpit-tui settings`: 0 with the table on stdout, 1 with tmux's words on stderr when it did not give the
/// values, 2 for an argument.
pub fn main(args: &[String]) -> i32 {
    if !args.is_empty() {
        crate::out::err_line("cockpit-tui: settings takes no argument");
        return 2;
    }
    let options = ALL.map(|s| s.option);
    match crate::data::global_options(&options) {
        Ok(now) => {
            crate::out::print(text(&now));
            0
        }
        Err(why) => {
            // it names each option asked for, and that is every one
            let why = why.replace(&options.join(", "), "settings");
            crate::out::err_line(format_args!("cockpit-tui: {why}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_default_is_the_one_its_reader_uses() {
        // the defaults that bash and tmux use, as the plugin's files write them
        let load = include_str!("../../cockpit.tmux");
        let bar = include_str!("../../scripts/lib/statusbar.conf");
        let fmt = include_str!("../../scripts/lib/fmt.sh");
        let theme = include_str!("theme.rs");
        let mut held = Vec::new();
        for s in ALL {
            let (o, d) = (s.option, s.default);
            let written = match s.group {
                KEYS if o == "@cockpit_menu_key" => load.contains(&format!("\"\") menuk={d} ;;")),
                KEYS => load.contains(&format!("$(key {o} {d})\n")),
                COLOURS => bar
                    .lines()
                    .any(|l| l.split_whitespace().eq(["set", "-goq", o, &format!("\"{d}\"")])),
                _ => continue,
            };
            assert!(written, "{o} has another default in bash than {d:?}");
            held.push(o);
            if s.group == COLOURS {
                let (on_bar, on_screen) = (
                    bar.contains(&format!("#{{{o}}}")),
                    theme.contains(&format!("\"{}\",", o.trim_end_matches("_light"))),
                );
                let when = match (on_bar, on_screen) {
                    (true, true) => When::Drawn,
                    (true, false) => When::Now,
                    _ => SCREEN,
                };
                assert_eq!(s.when, when, "{o}");
            }
        }
        // a switch whose reader asks for the other word: != off is on when unset, = on is off
        let ask = |o: &str| match default(o) {
            "on" => "!= off ]",
            _ => "= on ]",
        };
        let (board, path) = (
            include_str!("../../scripts/cockpit-board"),
            include_str!("../../scripts/tmux-open-path"),
        );
        for (o, file, before) in [
            ("@cockpit_statusbar", load, "[ \"$bar\" "),
            ("@cockpit_board_window", load, "if [ \"$(tmux show-option -gqv \"$3\")\" "),
            ("@cockpit_review_window", load, "if [ \"$(tmux show-option -gqv \"$3\")\" "),
            (
                "@cockpit_board_return",
                board,
                "[ \"$(tmux show-option -gqv @cockpit_board_return 2>/dev/null)\" ",
            ),
            ("@cockpit_md_view", path, "[ \"$(tmux show-option -gqv @cockpit_md_view)\" "),
            ("@cockpit_tui_fetch", load, "if [ \"$(tmux show-option -gqv @cockpit_tui_fetch)\" "),
        ] {
            assert!(file.contains(&format!("{before}{}", ask(o))), "{o}");
            held.push(o);
        }
        // the word that no reader names is the one an unset option gets
        let tm = include_str!("../../scripts/tm");
        for (o, written) in [
            (
                "@cockpit_touch",
                tm.contains(&format!("case ${{touch:-{}}} in", default("@cockpit_touch"))),
            ),
            (
                "@cockpit_icons",
                !bar.contains(&format!("@cockpit_icons}},{}", default("@cockpit_icons"))),
            ),
            (
                "@cockpit_glyphs",
                theme.contains(&format!("_ => Self::{}(),", default("@cockpit_glyphs"))),
            ),
        ] {
            assert!(written, "{o}");
            held.push(o);
        }
        assert_eq!(
            load.matches("$(key @cockpit_").count() + 1,
            ALL.iter().filter(|s| s.group == KEYS).count()
        );
        assert_eq!(
            bar.matches("set -goq @thm_").count(),
            ALL.iter().filter(|s| s.group == COLOURS).count()
        );
        for (o, var, file) in [
            ("@cockpit_popup_width", "pw", fmt),
            ("@cockpit_popup_height", "ph", fmt),
            ("@cockpit_panel_mode", "pmode", load),
        ] {
            assert!(file.contains(&format!("${{{var}:-{}}}", default(o))), "{o}");
            held.push(o);
        }
        assert_eq!(default("@cockpit_agents"), format!("^({})$", crate::data::KNOWN.trim()));
        held.push("@cockpit_agents");
        // the board's own: an unset option and the default read the same
        let mut same = |o: &'static str, read: &dyn Fn(&str) -> String| {
            assert_eq!(read(""), read(default(o)), "{o}");
            held.push(o);
        };
        same("@cockpit_layout_interval", &|v| format!("{:?}", crate::layout::every(v)));
        same("@cockpit_trace", &|v| format!("{:?}", crate::hook::trace::named(v)));
        same("@cockpit_switch", &|v| format!("{:?}", crate::data::accounts::is_auto(v)));
        same("@cockpit_panel_effort", &|v| {
            format!("{:?}", crate::panel::request::Effort::read(v))
        });
        same("@cockpit_bg_poll", &|v| {
            format!("{:?}", crate::poll::read_interval(&format!("0\u{1f}{v}\u{1f}off\u{1f}"), false))
        });
        for s in ALL.iter().filter(|s| s.option.starts_with("@cockpit_plugin_")) {
            same(s.option, &|v| format!("{:?}", crate::hook::plugin::switch("x", v)));
        }
        for (o, n) in [
            ("@cockpit_layout_keep", crate::layout::KEEP.to_string()),
            ("@cockpit_panel_history_keep", crate::panel::history::KEEP.to_string()),
            ("@cockpit_rewake_cap", crate::hook::plugins::review_gate::CAP.to_string()),
            ("@cockpit_warn_5h", crate::data::WARN_AT.0.to_string()),
            ("@cockpit_warn_7d", crate::data::WARN_AT.1.to_string()),
        ] {
            assert_eq!(default(o), n, "{o}");
            held.push(o);
        }
        for s in ALL.iter().filter(|s| !s.default.is_empty()) {
            assert!(held.contains(&s.option), "no check holds the default of {}", s.option);
        }
    }
}
