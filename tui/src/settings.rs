//! Every setting of cockpit in one table (#3119): its option, a plain name, its group, what it does, the
//! allowed values, the default, when a change counts and whether a screen may change it. `cockpit-tui
//! settings` prints it with the values now. [`SHOWN`] is what a screen only shows: environment variables,
//! files, and the fixed limits a user can feel. docs/reference/cli.md, "settings".
//!
//! An option that cockpit writes itself is state, and is not here. The defaults that bash uses stay in
//! `cockpit.tmux` and `scripts/lib`, so a load needs no binary, and a test below holds the two together.
use crate::panel::request::{Effort, time_limit};
use crate::panel::{app, ask};
use std::collections::HashMap;
use std::fmt::{self, Display};
use std::path::{Path, PathBuf};

mod carry;
mod claude;
pub(crate) mod saved;
mod screen;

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

/// The values a setting takes.
#[derive(Clone, Copy, Debug)]
pub enum Allowed {
    /// These words. The reader takes any other for the default and says nothing, so the words are the rule.
    Words(&'static [&'static str]),
    /// One of these words, each with what it means when that needs saying. The rest as [`Allowed::Rule`]: its
    /// reader's own rule, and what happens with another word.
    OneOf(&'static [(&'static str, &'static str)], fn(&str) -> bool, &'static str),
    /// In words, the rule its reader uses, and what happens with a value it refuses, empty when the
    /// default counts.
    Rule(&'static str, fn(&str) -> bool, &'static str),
    /// A key, which tmux judges.
    Key,
    /// Accounts, judged with the folders on this computer.
    Accounts,
    /// A colour, in words: tmux judges it for the bar, and a screen takes only `#rrggbb`.
    Colour(&'static str),
}

/// One setting: a global tmux option.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    pub option: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub about: &'static str,
    pub allowed: Allowed,
    /// Empty when unset has a meaning that no value has, which `about` says.
    pub default: &'static str,
    pub when: When,
    pub change: Change,
    /// What a bare number counts, or empty.
    pub unit: &'static str,
}

const KEYS: &str = "Keys";
const LOOK: &str = "Bar and look";
const WINDOWS: &str = "Popups and files";
const PANEL: &str = "Panel";
const ACCOUNTS: &str = "Accounts";
const LAYOUTS: &str = "Saved layouts";
const TMUX: &str = "tmux";
const BACKGROUND: &str = "Hooks and background";
const DOWNLOAD: &str = "Download";
const COLOURS: &str = "Colours";

/// The key of the session numbers.
const GO: &str = "@cockpit_go_key";
const ON_OFF: Allowed = Allowed::Words(&["on", "off"]);
const SWITCH: Allowed = Allowed::OneOf(
    &[("on", ""), ("off", ""), ("observe", "off, but the trace says what it would do")],
    |v| crate::hook::plugin::switch("", v).is_ok(),
    NO_HOOK,
);
/// The unit of a share that the option holds as what is left, and a person reads and types as what is used.
const USED: &str = "% used";
const SHARE: Allowed = Allowed::Rule(
    "a whole number from 0 to 100",
    |v| crate::data::warn_line(v, 0).is_ok(),
    "nothing warns",
);
const SIZE: Allowed = Allowed::Rule("columns or rows from 3, as 100, or a share from 3% to 100%", size, "no popup opens");
/// What a wrong word of the hooks' own options does: agents' states stop too.
const NO_HOOK: &str = "no hook of cockpit works";
/// What a wrong value of the panel's own calls does: a call costs money, so none goes with another value.
const NO_CALL: &str = "the panel asks no model";
const OPEN: When = When::Next("popup");
const SCREEN: When = When::Next("opening of a screen");
const CHECK: When = When::Next("check of the poller");
const HOOK: When = When::Next("hook call");

const fn key(option: &'static str, name: &'static str, about: &'static str, default: &'static str) -> Setting {
    row(option, name, about, Allowed::Key, default, When::Reload).of(KEYS)
}

const fn colour(option: &'static str, name: &'static str, about: &'static str, default: &'static str, when: When) -> Setting {
    let allowed = match when {
        When::Now => "#rrggbb, or another colour of tmux, as red or default",
        _ => "#rrggbb",
    };
    row(option, name, about, Allowed::Colour(allowed), default, when).of(COLOURS)
}

const fn row(
    option: &'static str,
    name: &'static str,
    about: &'static str,
    allowed: Allowed,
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
        unit: "",
    }
}

impl Setting {
    const fn of(self, group: &'static str) -> Setting {
        Setting { group, ..self }
    }

    const fn unit(self, unit: &'static str) -> Setting {
        Setting { unit, ..self }
    }

    /// `v` as it is shown.
    fn shown(&self, v: &str) -> String {
        match (self.unit, crate::data::agents::all_digits(v)) {
            ("", _) | (_, false) => or_unset(v),
            (USED, true) => format!("{}{USED}", self.typed(v)),
            (unit, true) => format!("{v} {unit}"),
        }
    }

    /// `v` as the box of the screen has it, and what is typed there as the option has it: a share that is left is
    /// typed as the share that is used. One that is no share stays as it is, for the check to refuse.
    fn typed(&self, v: &str) -> String {
        match crate::data::warn_line(v, 0) {
            Ok(share) if self.unit == USED && !v.is_empty() => (100 - share).to_string(),
            _ => v.to_string(),
        }
    }

    const fn change(self, change: Change) -> Setting {
        Setting { change, ..self }
    }
}

/// Each setting, a group's together, in the order they are shown.
#[rustfmt::skip]
pub static ALL: [Setting; 93] = [
    key("@cockpit_menu_key", "Menu", "Opens cockpit's menu.", "a"),
    key("@cockpit_board_key", "Board", "Opens the board.", "w"),
    key("@cockpit_panel_key", "Panel", "Opens the panel on the pane.", "f"),
    key("@cockpit_sessions_key", "Sessions", "Opens the list of sessions.", "s"),
    key(GO, "Open by number", "Opens a session by its number, then a window by its number. Unset, it is 0 when base-index is not 0.", "0"),
    key("@cockpit_jump_key", "Next that waits", "Opens the next pane that waits for you, or that has a review to send or to read.", "u"),
    key("@cockpit_review_key", "Board, second key", "Opens the board too. There r reviews an agent's changes.", "r"),
    key("@cockpit_info_key", "Info", "Opens the info screen of the pane.", "i"),
    key("@cockpit_branch_key", "Branches", "Opens the branches of the pane's repo, where you switch to one.", "b"),
    key("@cockpit_start_key", "Accounts", "Opens the accounts, where you start Claude on one of them.", "q"),
    key("@cockpit_move_key", "Move the window", "Moves the window to another session, or to a new one.", "M"),
    key("@cockpit_fullscreen_key", "Full screen", "Hides the bar and the borders of the session, and shows them again.", "e"),
    key("@cockpit_reload_key", "Reload", "Loads the tmux config and cockpit again.", "R"),

    row("@cockpit_statusbar", "Cockpit's bar", "Cockpit's status bar, borders and window names. Off gives you back your own.", ON_OFF, "on", When::Reload).of(LOOK),
    row("@cockpit_touch", "Touch", "Bigger places to tap on the bar and the borders, and the panel's big buttons. Auto is on a terminal under 100 columns.", Allowed::Words(&["on", "off", "auto"]), "auto", When::Now).of(LOOK),
    row("@cockpit_icons", "Icons", "The signs and borders of the board, the panel and the popups, and the signs of the menu and the branch on a pane's border. The Claude toolbar takes them with its next line.", Allowed::Words(&["unicode", "ascii", "nerd"]), "unicode", When::Drawn).of(LOOK),
    row("@cockpit_agents", "Agents", "The commands that count as an agent.", Allowed::Rule("^(a|b|c)$, each a command's name", agents, "cockpit's own list counts"), "^(claude|codex|aider|cursor|opencode|gemini|crush)$", When::Reload).of(LOOK),

    row("@cockpit_popup_width", "Popup width", "The most columns a popup takes. Each fits its screen, and none is made too small to use.", SIZE, "", OPEN).of(WINDOWS).unit("columns"),
    row("@cockpit_popup_height", "Popup height", "The most rows a popup takes. Each fits its screen, and none is made too small to use.", SIZE, "", OPEN).of(WINDOWS).unit("rows"),
    row("@cockpit_popup_corners", "Corners", "The corners of popups and menus. Square is for a font without the round signs. Lines you set in tmux stay.", Allowed::Words(&["round", "square"]), "round", When::Reload).of(WINDOWS),
    row("@cockpit_board_window", "Board in a window", "Opens the board of the board key in a window, not in a popup.", ON_OFF, "off", When::Reload).of(WINDOWS),
    row("@cockpit_board_return", "Back to the board", "Brings the board back after an action that left it. Off, only a refused action does.", ON_OFF, "on", When::Next("action")).of(WINDOWS),
    row("@cockpit_board_github", "GitHub on the board", "An open board asks GitHub every 2 minutes, with your gh login, for the state of the pull requests and issues it shows. Off, it asks nothing.", ON_OFF, "on", When::Now).of(WINDOWS),
    row("@cockpit_review_window", "Window, second key", "Opens the board of the second key in a window, not in a popup.", ON_OFF, "off", When::Reload).of(WINDOWS),
    row("@cockpit_md_view", "Cockpit's viewer", "Shows a clicked markdown file, and any file you view in the file browser, in cockpit's viewer. Off opens it in the editor.", ON_OFF, "on", When::Next("click")).of(WINDOWS),
    row("@cockpit_editor", "Editor", "The command that opens a file. Unset, it is VS Code when it is installed, else $VISUAL, else $EDITOR.", Allowed::Rule("a shell command, run as it is written", |_| true, ""), "", When::Next("file")).of(WINDOWS).change(Change::AfterShowing),

    row("@cockpit_panel_mode", "Panel layout", "Tablet has bigger buttons, for a finger. Auto is tablet where the bar has its touch buttons, and under Termux.", Allowed::OneOf(&[("auto", ""), ("pc", ""), ("tablet", "")], |v| crate::panel::tablet_mode(Some(v), false).is_ok(), ""), "auto", When::Next("panel")).of(PANEL),
    row("@cockpit_panel_effort", "Panel effort", "How hard the panel's Claude thinks. More costs more.", Allowed::OneOf(&[("low", "an explanation reads no files"), ("medium", ""), ("high", ""), ("xhigh", ""), ("max", "")], |v| Effort::named(v).is_some(), ""), "medium", When::Next("panel")).of(PANEL),
    row("@cockpit_panel_model", "Panel model", "The model the panel starts on. More in the panel picks another.", Allowed::OneOf(&[("auto", "haiku or sonnet, by the kind of call"), ("haiku", ""), ("sonnet", ""), ("opus", "")], |v| app::first_model(v).is_some(), NO_CALL), "auto", When::Next("panel")).of(PANEL),
    row("@cockpit_panel_timeout", "Panel time limit", "The seconds a panel call may take. A call that reads files, a question about code and \"Reuse it\" have fixed limits of their own.", Allowed::Rule("a whole number from 1 to 3600", |v| time_limit(v).is_some(), NO_CALL), "120", When::Next("panel")).of(PANEL).unit("seconds"),
    row("@cockpit_panel_history_keep", "Prompts kept", "How many of the newest written prompts the panel keeps. A lower number deletes the oldest.", Allowed::Rule("a whole number from 1", kept, "none is deleted"), "50", When::Next("panel")).of(PANEL).unit("prompts"),

    row("@cockpit_switch", "Switch accounts", "Who moves a pane to another account when its own is at its limit. Key is you, with m on the board. Auto is cockpit: a pane that works moves at the end of its turn, an idle one as soon as its account is at the limit.", Allowed::OneOf(&[("key", ""), ("auto", "")], |v| crate::data::accounts::is_auto(v).is_ok(), "no account is switched"), "key", When::Next("limit or end of a turn")).of(ACCOUNTS),
    row("@cockpit_pool", "Accounts to use", "The accounts a switch may use, the first one first. Unset, no pane is switched.", Allowed::Accounts, "", When::Next("switch")).of(ACCOUNTS),
    row("@cockpit_warn_5h", "Warn at, 5 hours", "The accounts, the toolbar and the board warn from this share used of the 5-hour limit. The option holds the share that is left: 10 left is 90% used.", SHARE, "10", When::Next("line of the toolbar, or opening of the board or the accounts")).of(ACCOUNTS).unit(USED),
    row("@cockpit_warn_7d", "Warn at, week", "The accounts, the toolbar and the board warn from this share used of the weekly limit. The option holds the share that is left: 3 left is 97% used.", SHARE, "3", When::Next("line of the toolbar, or opening of the board or the accounts")).of(ACCOUNTS).unit(USED),

    row("@cockpit_layout_interval", "Save every", "The minutes between two timed saves of the layout.", Allowed::Rule("1 to 999999, or off", |v| crate::layout::every(v).is_ok(), "no timed save runs"), "15", CHECK).of(LAYOUTS).unit("minutes"),
    row("@cockpit_layout_keep", "Saves kept", "How many of the newest layout saves stay. Of the older ones, one an hour for a day and one a day for a week stay too. A lower number deletes the others.", Allowed::Rule("a whole number from 1", kept, "no layout is saved"), "50", When::Next("save")).of(LAYOUTS).unit("saves"),

    row(MOUSE, "Mouse", "Taps and clicks on cockpit's bar, on a pane's border and on a path. In a popup they work without it, and the keys always do. A session with a value of its own keeps it.", ON_OFF, "on", When::Now).of(TMUX),
    row(STATUS, "tmux's bar", "The status bar that cockpit draws in, with the count of agents waiting for you. A number is how many lines it has. A session with a value of its own keeps it, as one in full screen does.", Allowed::OneOf(&[("on", ""), ("off", ""), ("2", ""), ("3", ""), ("4", ""), ("5", "")], |v| ["on", "off", "2", "3", "4", "5"].contains(&v), ""), "on", When::Now).of(TMUX),
    row(RENAME, "Windows named by their pane", "A window shows the name of its active pane. One that you named by hand keeps its name.", ON_OFF, "on", When::Now).of(TMUX),
    row(THEME, "Light or dark", "Which of the two sets of colours cockpit and tmux use. Detect asks the terminal. Choose light for a light terminal that gets the dark colours, as tmux can't detect each one.", Allowed::OneOf(&[("detect", ""), ("light", ""), ("dark", ""), ("terminal", "the terminal's own colours, and the dark set on the screens")], |v| ["detect", "light", "dark", "terminal"].contains(&v), ""), "detect", When::Drawn).of(TMUX),

    row("@cockpit_bg_poll", "Background check", "The seconds between two looks at background agents. Off also stops the timed layout saves. After off, a number set on the settings screen counts at once.", Allowed::Rule("a whole number from 1, or off", |v| crate::poll::every(v).is_some(), ""), "10", CHECK).of(BACKGROUND).unit("seconds"),
    row("@cockpit_rewake_cap", "Goal turns", "How many times in a row the end of a turn may send Claude on, as an active goal does. 0 is no limit. It needs the review hook.", Allowed::Rule("a whole number of up to 9 digits", |v| crate::hook::plugins::review_gate::count(v).is_some(), ""), "10", When::Next("end of a turn")).of(BACKGROUND).unit("turns"),
    row("@cockpit_trace", "Hook trace", "Which hook calls leave a line in the trace. Errors is only the calls that went wrong.", Allowed::OneOf(&[("on", ""), ("off", ""), ("errors", "")], |v| crate::hook::trace::named(v).is_ok(), NO_HOOK), "errors", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_pane-state", "Hook: state", "Writes what each agent does. Off, each pane keeps the state it has.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_session", "Hook: session", "Keeps each pane's session, folder and transcript, and gives Claude cockpit's note at a start.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_subagent-log", "Hook: subagents", "Keeps the list of a session's subagents, which the board shows.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_wake", "Hook: wake", "Starts the next look at background agents at once when a session starts, takes a prompt or stops.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_review-gate", "Hook: review", "Hands a waiting review to Claude at the end of a turn, marks changes to review with ◆, and holds the limit of goal turns. Off does none of these.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_writes", "Hook: files", "Keeps the list of files a session wrote, so that ◆ leaves out the files of another session.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_used", "Hook: skills", "Keeps the skills and MCP servers a session used, whose numbers the Claude toolbar shows.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_unseen", "Hook: unseen", "Notes whose work an agent does and whether you looked at its answer, for the board to bring up an answer you have not seen.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_ask", "Hook: questions", "Waits up to an hour for your answer from the board, while the question or the finished plan stands in the agent's pane too. Off, you answer in the pane alone.", SWITCH, "on", HOOK).of(BACKGROUND),

    row("@cockpit_tui_fetch", "Download at a load", "At each load, downloads cockpit's program when it is missing, old or not the chosen version. When no download fits, it builds it.", ON_OFF, "off", When::Reload).of(DOWNLOAD).change(Change::Never),
    row("@cockpit_tui_version", "Version to download", "The release to download. Unset, it is the one this cockpit needs.", Allowed::Rule("a release tag, as cockpit-tui-v1.2.3", tag, "nothing is downloaded"), "", When::Next("download")).of(DOWNLOAD).change(Change::Never),

    colour("@thm_bg", "Background", "Behind the bar.", "#16181d", When::Now),
    colour("@thm_fg", "Text", "Text.", "#e6e4df", When::Drawn),
    colour("@thm_surface", "Raised", "The current tab, tmux's messages and prompts, and the bottom line of a review, which reads it as it opens and only as #rrggbb. The windows, which are menus, popups and the panel, take this colour too, until you give them one of their own.", "#2a2f3a", When::Now),
    colour("@thm_window", "Windows", "Behind menus, popups and the panel. Unset, they have your own colour of Raised, or #16181d when you set none.", "", When::Now),
    colour("@thm_dim", "Quiet text", "Other tabs, the path, idle, and quiet text on a screen.", "#9097a3", When::Drawn),
    colour("@thm_accent", "Accent", "The session's name, the branch, the active border, the found word you are on in tmux's copy mode, and keys on a screen.", "#6cb6ff", When::Drawn),
    colour("@thm_needs", "Waiting for you", "An agent that waits, or that failed, and any error.", "#ff5f6d", When::Drawn),
    colour("@thm_error", "Warning", "A limit or a context that runs low, and a line that warns. What failed has the colour of Waiting for you.", "#ff9e3d", When::Drawn),
    colour("@thm_running", "Running", "An agent that works.", "#5fd38d", When::Drawn),
    colour(
        "@thm_behind",
        "Still runs",
        "Something still runs after the turn, or a turn is quiet.",
        "#e6c84f",
        When::Drawn,
    ),
    colour("@thm_done", "Done", "An agent that is done.", "#9097a3", When::Drawn),
    colour("@thm_review", "Review", "Code inside a line of an answer in the panel, and the border of the pane you marked in tmux.", "#5fd3d3", When::Drawn),
    colour("@thm_sel", "Marked text", "Behind the text you mark in the panel and in tmux's copy mode, the words a search finds there, the lines you select in the viewer and the lit row of tmux's lists.", "#2f5d8f", When::Drawn),
    colour("@thm_faint", "Lines", "Frames, lines, ignored files and names not checked yet.", "#717885", SCREEN),
    colour("@thm_code_text", "Code: text", "What is none of the others, in code that the viewer and the panel show.", "#cad3f5", SCREEN),
    colour("@thm_code_keyword", "Code: keywords", "A word of the language, as if or return.", "#c6a0f6", SCREEN),
    colour("@thm_code_string", "Code: strings", "Text in quotes.", "#a6da95", SCREEN),
    colour("@thm_code_number", "Code: numbers", "A number.", "#f5a97f", SCREEN),
    colour("@thm_code_comment", "Code: comments", "A comment.", "#6e738d", SCREEN),
    colour("@thm_bg_light", "Background, light", "The same on a light terminal.", "#f7f7f5", When::Now),
    colour("@thm_fg_light", "Text, light", "The same on a light terminal.", "#1b1e24", When::Drawn),
    colour("@thm_surface_light", "Raised, light", "The same on a light terminal.", "#e1e5ec", When::Now),
    colour("@thm_window_light", "Windows, light", "The same on a light terminal. Unset, they have your own colour of Raised, light, or #f7f7f5 when you set none.", "", When::Now),
    colour("@thm_dim_light", "Quiet text, light", "The same on a light terminal.", "#5c626c", When::Drawn),
    colour("@thm_accent_light", "Accent, light", "The same on a light terminal.", "#0a5fc2", When::Drawn),
    colour("@thm_needs_light", "Waiting for you, light", "The same on a light terminal.", "#c4122f", When::Drawn),
    colour("@thm_error_light", "Warning, light", "The same on a light terminal.", "#9a4c00", When::Drawn),
    colour("@thm_running_light", "Running, light", "The same on a light terminal.", "#1d7439", When::Drawn),
    colour("@thm_behind_light", "Still runs, light", "The same on a light terminal.", "#806200", When::Drawn),
    colour("@thm_done_light", "Done, light", "The same on a light terminal.", "#5c626c", When::Drawn),
    colour("@thm_review_light", "Review, light", "The same on a light terminal.", "#00737a", When::Drawn),
    colour("@thm_sel_light", "Marked text, light", "The same on a light terminal.", "#98b8e0", When::Drawn),
    colour("@thm_faint_light", "Lines, light", "The same on a light terminal.", "#7c828c", SCREEN),
    colour("@thm_code_text_light", "Code: text, light", "The same on a light terminal.", "#4c4f69", SCREEN),
    colour("@thm_code_keyword_light", "Code: keywords, light", "The same on a light terminal.", "#8839ef", SCREEN),
    colour("@thm_code_string_light", "Code: strings, light", "The same on a light terminal.", "#40a02b", SCREEN),
    colour("@thm_code_number_light", "Code: numbers, light", "The same on a light terminal.", "#fe640b", SCREEN),
    colour("@thm_code_comment_light", "Code: comments, light", "The same on a light terminal.", "#6c6f85", SCREEN),
];

/// The default of `option`, empty for one that is no setting.
pub fn default(option: &str) -> &'static str {
    ALL.iter().find(|s| s.option == option).map_or("", |s| s.default)
}

impl Allowed {
    /// The words to pick from, each with what it means. None when it takes a text.
    fn words(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Allowed::Words(words) => words.iter().map(|w| (*w, "")).collect(),
            Allowed::OneOf(words, ..) => words.to_vec(),
            _ => vec![],
        }
    }
}

impl Display for Allowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Allowed::Words([rest @ .., last]) => write!(f, "{} or {last}", rest.join(", ")),
            Allowed::Words([]) => Ok(()),
            Allowed::OneOf(words, ..) => {
                for (i, (word, means)) in words.iter().enumerate() {
                    let gap = match words.len() - i {
                        _ if i == 0 => "",
                        1 => " or ",
                        _ => ", ",
                    };
                    write!(f, "{gap}{word}")?;
                    if !means.is_empty() {
                        write!(f, " ({means})")?;
                    }
                }
                Ok(())
            }
            Allowed::Rule(words, ..) | Allowed::Colour(words) => f.write_str(words),
            Allowed::Key => f.write_str("a tmux key name, or off"),
            Allowed::Accounts => f.write_str("names of accounts, with spaces between"),
        }
    }
}

impl Display for When {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            When::Now => f.write_str("at once"),
            When::Reload => f.write_str("after a reload"),
            When::Drawn => f.write_str("at once where tmux draws it, and on a screen when it opens again"),
            When::Next(what) => write!(f, "at the next {what}"),
        }
    }
}

/// How the value now of a [`Shown`] row is read.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// An environment variable, as tmux passes it on, and what holds when it is unset.
    Environment(&'static str),
    /// Cockpit's own folder in the one that this variable names, or in this one of the home folder, and which
    /// variable decides.
    Folder(&'static str, &'static str),
    /// A file or folder, by its existence alone: nothing in it is read, as one can hold a token.
    File(fn(&Env) -> Option<PathBuf>),
    /// Files that tmux names itself, by this format of its own.
    Loaded(&'static str),
    /// A value that is fixed in the code.
    Fixed(fn() -> String),
}

/// One row that a screen only shows: a setting that is no tmux option, or a limit the user can feel.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    pub kind: Kind,
    pub name: &'static str,
    pub about: &'static str,
}

const fn env(name: &'static str, unset: &'static str, about: &'static str) -> Shown {
    Shown {
        kind: Kind::Environment(unset),
        name,
        about,
    }
}

const fn file(name: &'static str, path: fn(&Env) -> Option<PathBuf>, about: &'static str) -> Shown {
    Shown {
        kind: Kind::File(path),
        name,
        about,
    }
}

const fn fixed(name: &'static str, value: fn() -> String, about: &'static str) -> Shown {
    Shown {
        kind: Kind::Fixed(value),
        name,
        about,
    }
}

/// The environment as tmux passes it on, which the popups of cockpit run with.
pub struct Env(HashMap<&'static str, String>);

impl Env {
    fn var(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// The config folder's variable, and the home folder.
    fn config(&self) -> (Option<&str>, Option<&str>) {
        (self.var("XDG_CONFIG_HOME"), self.var("HOME"))
    }
}

/// What only the paths of [`Kind::File`] and [`Kind::Folder`] need.
const PLACES: [&str; 3] = ["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"];

/// Claude Code's own settings.
fn claudes(e: &Env) -> Option<PathBuf> {
    let os = |k| e.var(k).map(std::ffi::OsStr::new);
    Some(crate::data::config_dir_for(os("CLAUDE_CONFIG_DIR"), os("HOME"))?.join("settings.json"))
}

fn tokens(e: &Env) -> Option<PathBuf> {
    let (config, home) = e.config();
    let one = crate::fleet::accounts_token::token_path(config, home, "any")?;
    one.parent().map(PathBuf::from)
}

fn rules(e: &Env) -> Option<PathBuf> {
    let (config, home) = e.config();
    crate::ask::rules::paths_from(config, e.var("XDG_STATE_HOME"), home).map(|(rules, _)| rules)
}

fn prompts(e: &Env) -> Option<PathBuf> {
    let (config, home) = e.config();
    crate::panel::prompts::dir_in(config, home)
}

fn templates(e: &Env) -> Option<PathBuf> {
    let (config, home) = e.config();
    crate::panel::template::dir_in(config, home)
}

/// revdiff's config, as `revdiff_config_excludes` in scripts/lib/review-diff.sh finds it.
fn revdiff(e: &Env) -> Option<PathBuf> {
    let named = e.var("REVDIFF_CONFIG").map(PathBuf::from);
    named.or_else(|| Some(PathBuf::from(e.var("HOME")?).join(".config/revdiff/config")))
}

/// A panel call's caps, in dollars and in time.
fn caps(usd: f64, time: std::time::Duration) -> String {
    format!("{usd:.2} USD and {} s", time.as_secs())
}

fn mib(bytes: u64) -> String {
    format!("{} MiB", bytes >> 20)
}

/// Each row that is only shown, a kind's together.
#[rustfmt::skip]
pub const SHOWN: [Shown; 37] = [
    env("COCKPIT_CLAUDE", "claude on PATH", "The claude to run."),
    env("COCKPIT_LOG", "tui.log in the state folder", "The log file."),
    env("COCKPIT_READONLY", "off", "With any text, the board and the panel change nothing."),
    env("COCKPIT_TMUX", "tmux on PATH", "The tmux to run. An empty one names none."),
    env("COCKPIT_TUI_BIN", "bin/cockpit-tui in the plugin's folder", "The board's program, as a full path."),
    env("COCKPIT_TUI_REPO", "the project's own", "The GitHub repo the board is downloaded from."),
    env("COCKPIT_TUI_RELEASES", "the repo's releases", "The address the board is downloaded from."),
    env("COCKPIT_TUI_OFFLINE", "off", "With any text, nothing is downloaded."),
    env("COCKPIT_GITHUB", "https://github.com", "The address bootstrap.sh downloads from."),
    env("NO_COLOR", "off", "With any text, no colours."),
    env("VISUAL", "EDITOR", "The editor for a file, when Cockpit's own option names none."),
    env("EDITOR", "none", "The same, when VISUAL is unset too."),
    env("REVDIFF_CONFIG", "~/.config/revdiff/config", "The config file of revdiff, which draws the reviews."),
    env("REVDIFF_EXCLUDE", "none", "Files that revdiff leaves out of a review."),
    env("CLAUDE_CONFIG_DIR", "~/.claude", "The folder of Claude Code's config and login."),

    Shown { kind: Kind::Folder("XDG_STATE_HOME", ".local/state"), name: "State folder", about: "Where cockpit keeps its log, the saved layouts, the reviews, the panel's last prompts, the accounts' readings and the hooks' notes on each session. XDG_STATE_HOME moves it." },
    Shown { kind: Kind::Folder("XDG_CONFIG_HOME", ".config"), name: "Settings folder", about: "Where cockpit keeps what you set: the settings of this screen, the ask rules, the panel's prompts and templates, and the account tokens. XDG_CONFIG_HOME moves it." },
    Shown { kind: Kind::Loaded("config_files"), name: "tmux config", about: "The files tmux looks for at its start, there or not." },
    file("Ask rules", rules, "The rules that answer some of Claude's questions, once you accepted them."),
    file("Panel prompts", prompts, "Your own prompts, in place of cockpit's."),
    file("Templates", templates, "The panel's saved templates."),
    file("Account tokens", tokens, "A login token for each account that has one. Only counted."),
    file("Claude Code settings", claudes, "Claude Code's own, with cockpit's hooks and status line."),
    file("revdiff config", revdiff, "The config of the tool that draws the reviews."),

    fixed("Panel call that reads files first", || caps(app::EXPLORE_BUDGET_USD, app::EXPLORE_TIMEOUT), "What one may cost and how long it may take. An Explain that reads no files may cost the same."),
    fixed("Explain at high effort", || caps(app::EXPLAIN_DEEP_BUDGET_USD, app::EXPLAIN_DEEP_TIMEOUT), "The same, for the efforts high, xhigh and max."),
    fixed("Question about code", || caps(ask::BUDGET_USD, ask::TIMEOUT), "The same, for a question from the file viewer."),
    fixed("Code sent with a question", || format!("{} lines and {} KiB", ask::MAX_LINES, ask::MAX_BYTES >> 10), "Claude reads the rest itself."),
    fixed("Making a text reusable", || format!("{} s", app::REUSE_TIMEOUT.as_secs()), "How long the panel's call for \"Reuse it\" may take."),
    fixed("Panel text", || format!("{} characters", app::MAX_DRAFT), "The longest text you can type in the panel."),
    fixed("File viewer", || mib(crate::mdview::MAX_FILE), "The largest file it opens."),
    fixed("File in a review", || mib(crate::data::gitsafe::BIGCAP), "A larger file is named and not shown."),
    fixed("Basket", || format!("{} references", crate::basket::MAX_REFS), "The most it holds."),
    fixed("Pane name", || format!("{} characters, {} for one a Claude gives", crate::name::MAX, crate::name::OWN_MAX), "The longest name."),
    fixed("Pane description", || format!("{} columns", crate::name::DESC_MAX), "The longest description."),
    fixed("Context on the bar", || format!("from {CONTEXT_FROM} %"), "How full a Claude's context is before the bar shows it."),
    fixed("Touch buttons", || format!("under {TOUCH_UNDER} columns"), "How narrow the terminal is before they show by themselves."),
];

/// The two limits that `scripts/lib/statusbar.conf` holds.
pub(crate) const CONTEXT_FROM: u32 = 80;
const TOUCH_UNDER: u32 = 100;

/// Where the count of a folder's files stops.
const MOST: usize = 1000;

/// What is at `path`, by its existence alone: a folder with the count of the files under it.
fn there(path: &Path) -> String {
    fn count(dir: &Path, n: &mut usize) -> std::io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            if *n >= MOST {
                break;
            }
            let e = e?;
            if e.file_type()?.is_dir() { count(&e.path(), n)? } else { *n += 1 }
        }
        Ok(())
    }
    let mut n = 0;
    let said = std::fs::metadata(path).and_then(|m| match m.is_dir() {
        true => count(path, &mut n).map(|()| match n {
            1 => "1 file".into(),
            MOST => format!("{MOST} files or more"),
            n => format!("{n} files"),
        }),
        false => Ok("there".into()),
    });
    let said = said.unwrap_or_else(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "none".into(),
        _ => format!("cannot be read: {e}"),
    });
    format!("{said}, {}", safe(&path.to_string_lossy()))
}

/// Cockpit's folder by the one XDG rule, and which variable decides it.
fn folder(env: &Env, var: &str, fallback: &str) -> (String, String) {
    let Some((base, by)) = crate::store::xdg_by(env.var(var), env.var("HOME"), fallback) else {
        return ("none".into(), format!("neither {var} nor HOME is a full path"));
    };
    let by = match by {
        crate::store::By::Var => format!("from {var}"),
        crate::store::By::Home => format!("from HOME, as {var} holds no full path"),
    };
    (safe(&base.join("tmux-cockpit").to_string_lossy()), by)
}

/// A value as it is shown: the user's text on one line, with no control character and [`no_secret`].
fn safe(v: &str) -> String {
    crate::pick::clean(&no_secret(v))
}

/// The user's text with no secret the panel would leave out, and no name and password of an address. It takes the
/// raw text, as a key after a line break starts a word there.
fn no_secret(v: &str) -> String {
    let text = crate::panel::redact::redact_clean(v).0;
    let (mut out, mut from) = (String::new(), 0);
    while let Some(at) = text[from..].find("://").map(|n| from + n) {
        out.push_str(&text[from..at + 3]);
        from = at + 3;
        if let Some(user) = crate::panel::redact::user_part(&text, at) {
            out.push_str(crate::panel::redact::HIDDEN);
            from = user.end;
        }
    }
    out + &text[from..]
}

/// The names tmux is asked for, for [`shown`].
fn asked() -> Vec<&'static str> {
    let of = |s: &Shown| match s.kind {
        Kind::Environment(_) => Some(s.name),
        Kind::Loaded(format) => Some(format),
        Kind::Folder(..) | Kind::File(_) | Kind::Fixed(_) => None,
    };
    SHOWN.iter().filter_map(of).chain(PLACES).collect()
}

const ENVIRONMENT: Group = (
    "Environment",
    ", as tmux passes it on. `tmux set-environment -g NAME value` sets one. Only shown on a screen.",
);
const FILES: Group = ("Files", ". Only shown on a screen, and never what is in them.");
const FIXED: Group = ("Fixed limits", ", with no setting");
/// A group's heading, and what the text says after it.
type Group = (&'static str, &'static str);

/// One row of the text and of the screen, its values [`safe`].
struct Entry {
    group: Group,
    name: &'static str,
    /// Empty for what is no setting.
    option: &'static str,
    now: String,
    changed: bool,
    /// Where the value comes from. It can be empty.
    was: String,
    /// The default of a setting that has another value, else empty.
    default: String,
    about: &'static str,
    /// The allowed values, and when a change counts.
    rule: String,
    /// None for what is no setting.
    setting: Option<&'static Setting>,
    /// The value that counts, whole, or None when [`safe`] hides a part of it.
    raw: Option<String>,
    /// For a saved value, the one it goes back to and where that comes from.
    back: Option<(String, &'static str)>,
    /// The value of tmux.conf that a saved one hides now.
    hides: Option<String>,
}

/// Whether [`safe`] hides a part of `v`.
fn hides(v: &str) -> bool {
    let shown = safe(v);
    shown != v && shown.contains(crate::panel::redact::HIDDEN)
}

fn or_unset(v: &str) -> String {
    if v.is_empty() { "unset".to_string() } else { safe(v) }
}

fn setting(s: &'static Setting, now: &str, marks: &saved::Marks) -> Entry {
    let changed = !now.is_empty() && now != s.default;
    let from = saved::source(s, now, marks);
    let change = match s.change {
        Change::Free => "",
        Change::AfterShowing => " A screen changes it only after it showed the whole command.",
        Change::Never => " Only shown on a screen.",
    };
    Entry {
        group: (s.group, ""),
        name: s.name,
        option: s.option,
        now: s.shown(if changed { now } else { s.default }),
        changed,
        was: from.said().to_string(),
        default: if changed { s.shown(s.default) } else { String::new() },
        about: s.about,
        rule: format!("Allowed: {}. A change counts {}.{change}", s.allowed, s.when),
        setting: Some(s),
        raw: Some(if changed { now } else { s.default })
            .filter(|v| safe(v) == **v)
            .map(str::to_string),
        back: marks.contains_key(s.option).then(|| saved::back(s.option, now, marks)),
        hides: match from {
            saved::Source::Screen(conf) => conf,
            _ => None,
        },
    }
}

/// `passed` holds tmux's answer for each of [`asked`].
fn shown(passed: &[String]) -> Vec<Entry> {
    let env = Env(asked().into_iter().zip(passed.iter().cloned()).collect());
    let mut passed = passed.iter().map(|v| safe(v));
    let of = |s: &Shown| {
        let (group, changed, now, was) = match s.kind {
            Kind::Environment(unset) => match passed.next().unwrap_or_default() {
                v if v.is_empty() => (ENVIRONMENT, false, "unset or empty".to_string(), unset.to_string()),
                v => (ENVIRONMENT, true, v, format!("unset, it is {unset}")),
            },
            Kind::Loaded(_) => {
                let v = passed.next().filter(|v| !v.is_empty());
                (FILES, false, v.unwrap_or_else(|| "none".into()), String::new())
            }
            Kind::Folder(var, fallback) => {
                let (at, by) = folder(&env, var, fallback);
                (FILES, false, at, by)
            }
            Kind::File(path) => (
                FILES,
                false,
                path(&env).map_or_else(|| "no home folder".into(), |p| there(&p)),
                String::new(),
            ),
            Kind::Fixed(value) => (FIXED, false, value(), String::new()),
        };
        Entry {
            group,
            name: s.name,
            option: "",
            now,
            changed,
            was,
            default: String::new(),
            about: s.about,
            rule: String::new(),
            setting: None,
            raw: None,
            back: None,
            hides: None,
        }
    };
    SHOWN.iter().map(of).collect()
}

/// Every row as `saw` has it: the settings, then what is only shown.
fn entries(saw: &saved::Saw) -> Result<Vec<Entry>, String> {
    let now = |o: &str| saw.live.get(o).map_or("", String::as_str);
    let mut all: Vec<Entry> = ALL.iter().map(|s| setting(s, now(s.option), &saw.was)).collect();
    all.extend(shown(&crate::data::passed_on(&asked())?));
    Ok(all)
}

fn text(all: &[Entry]) -> String {
    let mut out = String::new();
    let mut group = "";
    for e in all {
        if e.group.0 != group {
            let gap = if group.is_empty() { "" } else { "\n" };
            out.push_str(&format!("{gap}{}{}\n", e.group.0, e.group.1));
            group = e.group.0;
        }
        let mark = if e.changed { "*" } else { " " };
        let default = Some(format!("default {}", e.default)).filter(|_| !e.default.is_empty());
        let was: Vec<String> = [e.was.clone()].into_iter().filter(|w| !w.is_empty()).chain(default).collect();
        let was = if was.is_empty() {
            String::new()
        } else {
            format!(" ({})", was.join(", "))
        };
        let option = if e.option.is_empty() {
            String::new()
        } else {
            format!("    {}\n", e.option)
        };
        let rule = if e.rule.is_empty() { String::new() } else { format!(" {}", e.rule) };
        out.push_str(&format!("{mark} {}: {}{was}\n{option}    {}{rule}\n", e.name, e.now, e.about));
    }
    out
}

/// How many to keep, by the rule of both readers.
fn kept(v: &str) -> bool {
    crate::store::keep_count("", "", v, 1).is_ok()
}

/// A popup's most, as [`crate::fit::cells`] takes it.
fn size(v: &str) -> bool {
    crate::fit::cells(v, 100).is_some()
}

/// The agents list as `cockpit.tmux` takes it: the names between `^(` and `)$`, none for a list it refuses.
fn agents_in(v: &str) -> Option<&str> {
    let names = v.strip_prefix("^(")?.strip_suffix(")$")?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"_.|-".contains(&b);
    (!names.is_empty() && names.bytes().all(plain)).then_some(names)
}

fn agents(v: &str) -> bool {
    agents_in(v).is_some()
}

/// The form of a release's tag, a candidate's as `cockpit-tui-v1.2.3-rc.4` too, as `semver_ge` in
/// scripts/lib/vnum.sh reads it. Whether it is new enough is `tui-fetch`'s to say, as the floor is the plugin's.
fn tag(v: &str) -> bool {
    let Some(version) = v.strip_prefix("cockpit-tui-v") else {
        return false;
    };
    let (core, candidate) = version.split_once('-').map_or((version, None), |(c, p)| (c, Some(p)));
    let word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    core.split('.').count() == 3 && core.split('.').all(crate::data::agents::all_digits) && candidate.is_none_or(|p| p.split('.').all(word))
}

/// The list the formats match, which a load makes from [`AGENTS`].
const GLOB: &str = "@cockpit_agents_glob";
const AGENTS: &str = "@cockpit_agents";

/// The options of tmux itself that cockpit depends on and does not set.
const MOUSE: &str = "mouse";
const STATUS: &str = "status";
const RENAME: &str = "automatic-rename";
const THEME: &str = "theme";

/// An option whose name was retired in #3146, and the one that has its work. The check names it, and nothing reads it.
const RETIRED: (&str, &str) = ("@cockpit_glyphs", "@cockpit_icons");

/// What to do about the retired name.
fn retired() -> String {
    format!("set {} in its place", RETIRED.1)
}

/// Whether `s`, whose value is `now`, has one of the user's.
fn has_value(s: &Setting, now: &str) -> bool {
    ![s.default, ""].contains(&now)
}

/// The settings whose names are nearest to `name`, which is no setting, when that is up to two letters away. A
/// name farther away may be one that an older cockpit wrote, which stays on the server until tmux restarts.
fn meant(name: &str) -> Vec<&'static Setting> {
    // the width of the branch on the bar, which the load writes
    if name == "@cockpit_branch_len" {
        return vec![];
    }
    let near = ALL.iter().map(|s| apart(name, s.option)).min().filter(|n| (1..=2).contains(n));
    ALL.iter().filter(|s| near == Some(apart(name, s.option))).collect()
}

/// How many letters to change, add or drop to make `a` of `b`.
fn apart(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut corner = i;
        row[0] = i + 1;
        for (j, y) in b.bytes().enumerate() {
            let swap = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = swap.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// One thing the check found: whether the hooks stop with it, the option, what is wrong and what to do.
struct Found {
    fails: bool,
    option: String,
    wrong: String,
    right: String,
    /// The whole value it has now.
    now: String,
    fix: Fix,
}

/// The one change that puts a [`Found`] right.
#[derive(Clone, Copy)]
enum Fix {
    /// The setting takes its default.
    Default(&'static Setting),
    /// The setting that a misspelt name means takes its value.
    Meant(&'static Setting),
    /// None that cockpit can make.
    None,
}

impl Fix {
    fn default_of(s: &'static Setting) -> Self {
        if s.change == Change::Never { Fix::None } else { Fix::Default(s) }
    }
}

/// The key `v` names, spelled as tmux binds it: `\\;` is how tmux.conf writes the key `;`.
fn key_of(s: &Setting, v: &str) -> String {
    let k = if v.is_empty() { s.default } else { v };
    k.strip_suffix("\\;").map_or(k.to_string(), |k| format!("{k};"))
}

/// What is wrong with `v` as a value of `s`, and whether it stops every hook. None when its reader takes
/// it.
fn refused(s: &Setting, v: &str) -> Option<(bool, String)> {
    let is = |then: &str| format!("is {:?}, so {then}", safe(v));
    let default = format!("it counts as {}", s.default);
    match s.allowed {
        Allowed::Key => {
            let k = key_of(s, v);
            if k == "off" || k == s.default {
                None
            } else if !plain_key(&k) {
                Some((false, is("the settings do not take it as a key")))
            } else {
                tmux_refuses(&k).then(|| (false, is("no key opens it")))
            }
        }
        _ if v.is_empty() => None,
        Allowed::Words(words) => (!words.contains(&v)).then(|| (false, is(&default))),
        Allowed::Rule(_, takes, then) | Allowed::OneOf(_, takes, then) => {
            let what = if then.is_empty() { default.as_str() } else { then };
            (!takes(v)).then(|| (what == NO_HOOK, is(what)))
        }
        Allowed::Accounts => no_pool(v).map(|why| (false, format!("is refused, so no account is switched: {why}"))),
        Allowed::Colour(_) => {
            let bar = s.when != SCREEN && !tmux_draws(v);
            let screens = s.when != When::Now && crate::theme::hex(v).is_none();
            let then = match (bar, screens) {
                (true, true) => "the bar has no colour there and the screens draw the default",
                (true, false) => "the bar has no colour there",
                (false, true) if s.when == SCREEN => "the screens draw the default",
                (false, true) => "the screens draw the default, and the bar alone has it",
                (false, false) => return None,
            };
            Some((false, is(then)))
        }
    }
}

/// What is wrong with `v`, a value that the reader of `option` refused, and what to use.
pub(crate) fn no(option: &str, v: &str) -> String {
    let found = ALL.iter().find(|s| s.option == option);
    let why = found.and_then(|s| Some(format!("{}: use {}", refused(s, v)?.1, s.allowed)));
    format!("{option} {}", why.unwrap_or_else(|| "is wrong".into()))
}

fn on_one_key(other: &str, k: &str) -> String {
    format!("is on {k:?}, as {other} is, so only one of them works")
}

/// Whether tmux knows no key `v` of `option`.
fn refused_key(option: &str, v: &str) -> bool {
    ALL.iter().any(|s| s.option == option && refused(s, v).is_some())
}

/// Two settings on one key: the one to name, the other and the key.
type Clash = (&'static str, &'static str, String);

/// Each two settings on one key, with `now` the value of each option.
fn clashes<'a>(now: &dyn Fn(&str) -> &'a str) -> Vec<Clash> {
    let mut keys: Vec<(&str, String, bool)> = Vec::new();
    let mut found = Vec::new();
    for s in ALL.iter().filter(|s| matches!(s.allowed, Allowed::Key)) {
        let k = key_of(s, now(s.option));
        // unset, prefix 0 is cockpit's only where the load took it
        let unbound = s.option == GO && now(GO).is_empty() && now("@cockpit_go_bound") != k;
        if k == "off" || unbound {
            continue;
        }
        let changed = k != s.default;
        for (other, _, theirs) in keys.iter().filter(|(_, held, _)| *held == k) {
            // the changed one is named, and the later one when both are
            let (this, other) = if changed || !theirs {
                (s.option, *other)
            } else {
                (*other, s.option)
            };
            found.push((this, other, k.clone()));
        }
        keys.push((s.option, k, changed));
    }
    found
}

/// What is wrong in `set`, every global option with its value. `share` says which share a limit's line takes where
/// the words are read: the option holds the one left, and the screen's box the one used.
fn wrong(set: &[(String, String)], share: &str) -> Vec<Found> {
    let now = |o: &str| set.iter().find(|(n, _)| n == o).map_or("", |(_, v)| v.as_str());
    let mut found = Vec::new();
    let mut add = |fails, option: &str, wrong: String, right: String, fix: Fix| {
        found.push(Found {
            now: now(option).into(),
            fix,
            fails,
            option: option.into(),
            wrong,
            right,
        });
    };
    for s in &ALL {
        if let Some((fails, wrong)) = refused(s, now(s.option)) {
            let of = if s.unit == USED { format!(", {share}") } else { String::new() };
            add(fails, s.option, wrong, format!("use {}{of}", s.allowed), Fix::default_of(s));
        }
    }
    // each is a value that tmux takes, and a user can want it. With @cockpit_statusbar off cockpit has no bar, no
    // borders and names no window, and with a name format of the user's own it names none either
    let bar = now("@cockpit_statusbar") != "off";
    let names = now("automatic-rename-format").contains("@cockpit_window_name");
    let taps = if bar {
        "is off, so taps and clicks on the bar, a border or a path do nothing"
    } else {
        "is off, so taps and clicks on a path do nothing"
    };
    for (option, then, asked) in [
        (MOUSE, taps, true),
        (
            STATUS,
            "is off, so cockpit's bar is not shown, nor its count of agents waiting for you",
            bar,
        ),
        (RENAME, "is off, so a window does not get the name of its pane", names),
    ] {
        if let Some(s) = ALL.iter().find(|s| s.option == option && asked && now(option) == "off") {
            add(false, option, then.into(), "use on".into(), Fix::default_of(s));
        }
    }
    let mut named = Vec::new();
    for (option, other, k) in clashes(&now) {
        let wrong = on_one_key(other, &k);
        // a key that tmux does not know is named already
        if !named.contains(&option) && !refused_key(option, now(option)) {
            named.push(option);
            let fix = ALL.iter().find(|s| s.option == option).map_or(Fix::None, Fix::default_of);
            add(false, option, wrong, "give one of them another key".into(), fix);
        }
    }
    // each load writes both, so another list in its place was set by hand. With none made yet, the load that
    // writes them is still to come after an update
    let (glob, made) = (now(GLOB), now("@cockpit_agents_made"));
    if !glob.is_empty() && !made.is_empty() && glob != made {
        add(
            false,
            GLOB,
            "was set by hand, and each load overwrites it".into(),
            format!("set {AGENTS}, and reload"),
            Fix::None,
        );
    }
    let marks = saved::marks(now(saved::MARK));
    for (name, v) in set.iter().filter(|(n, _)| n.starts_with("@cockpit_")) {
        let near = meant(name);
        let (fix, right) = match near[..] {
            _ if name == RETIRED.0 => (Fix::None, retired()),
            [] => continue,
            // a value the user gave the right name is not replaced by an older one
            [s] if has_value(s, now(s.option)) || marks.get(s.option).is_some_and(|w| has_value(s, &w.set)) => (
                Fix::None,
                format!("the nearest is {}, which has a value, so take this name out of tmux.conf", s.option),
            ),
            // no screen shows it whole, and what is saved has to be read first
            [s] if hides(v) => (
                Fix::None,
                format!(
                    "the nearest is {}. The value holds a secret, so correct the name in tmux.conf",
                    s.option
                ),
            ),
            [s] if s.change != Change::Never => match saved::left_out(s.option, v) {
                None => (Fix::Meant(s), format!("the nearest is {}", s.option)),
                Some(why) => (Fix::None, format!("the nearest is {}, and the value {why}", s.option)),
            },
            _ => {
                let names: Vec<_> = near.iter().map(|s| s.option).collect();
                (Fix::None, format!("the nearest is {}", names.join(" or ")))
            }
        };
        let right = match fix {
            Fix::None => format!("{right}. tmux keeps the old one until it restarts"),
            _ => right,
        };
        let wrong = if name == RETIRED.0 {
            "does nothing any more"
        } else {
            "is no setting of cockpit, so it does nothing"
        };
        add(false, &crate::pick::clean(name), wrong.into(), right, fix);
    }
    found
}

/// Whether `k` has the form of a tmux key: modifiers, then one character or a name. Nothing longer gets to tmux,
/// which could read it as an option or a format.
fn plain_key(k: &str) -> bool {
    let mut key = k;
    while let Some(rest) = ["C-", "c-", "M-", "m-", "S-", "s-", "^"]
        .iter()
        .find_map(|m| key.strip_prefix(m))
        .filter(|r| !r.is_empty())
    {
        key = rest;
    }
    let one = |t: &str| t.chars().count() == 1 && !t.contains(char::is_control);
    // the keypad has names as `KP/`
    one(key) || key.strip_prefix("KP").is_some_and(one) || !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Whether tmux knows no such key. `k` is a [`plain_key`].
fn tmux_refuses(k: &str) -> bool {
    let k = crate::branch::semi_esc(k.into());
    // a key with nothing on it is `unknown key`, and tmux knows it
    crate::data::tmux_said(&["list-keys", "-T", "prefix", "--", &k]).is_err_and(|e| e.to_string().contains("invalid key"))
}

/// Whether tmux knows the colour `v`.
fn tmux_draws(v: &str) -> bool {
    let hex = v
        .strip_prefix('#')
        .is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    // a name goes into a format, so only plain letters do
    let plain = v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' ');
    let known =
        || crate::data::tmux_said(&["display-message", "-p", &format!("#{{c:#{{l:{v}}}}}")]).map_or(true, |rgb| !rgb.trim().is_empty());
    hex || ["default", "terminal"].iter().any(|w| w.eq_ignore_ascii_case(v)) || plain && known()
}

/// Why `v` names no accounts of this computer.
fn no_pool(v: &str) -> Option<String> {
    crate::data::accounts::pool(v, &crate::data::accounts::listed())
        .err()
        .map(String::from)
}

/// `cockpit-tui settings check`'s lines: `warn` or `fail`, the option, what is wrong and what to do, split by tabs.
fn check() -> Result<String, String> {
    let set = crate::data::every_global()?;
    let line = |f: Found| {
        let level = if f.fails { "fail" } else { "warn" };
        format!("{level}\t{}\t{}\t{}\n", f.option, f.wrong, f.right)
    };
    Ok(wrong(&set, "the share that is left").into_iter().map(line).collect())
}

/// `cockpit-tui settings`: 0 with the table on stdout. `settings screen` draws it. `settings check`: 0 with a line for each wrong value, two
/// keys on one letter and an option that no setting has, and none when all is right. 1 with tmux's words on stderr
/// when it did not give the values, 2 for another argument.
pub fn main(args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match words[..] {
        [] => crate::data::every_global()
            .and_then(|set| entries(&saved::saw(set)))
            .map(|all| text(&all)),
        ["screen"] => return screen::main(),
        ["check"] => check(),
        ["load"] => saved::load(),
        ["set", option, value] | ["set", "--shown", option, value] => match saved::set(option, value, words.len() == 4, None) {
            Err(saved::No::ShowFirst(why)) => {
                crate::out::err_line(why);
                return 3;
            }
            Err(saved::No::Because(why)) => Err(why),
            Ok(said) => Ok(said),
        },
        ["export", file] => carry::export(Path::new(file)),
        ["import", file] => carry::import(Path::new(file)),
        ["reset"] => saved::changed(),
        ["reset", ..] => saved::reset(&args[1..], None),
        _ => {
            crate::out::err_line(
                "cockpit-tui: settings takes no argument, screen, check, load, set [--shown] <option> <value>, reset [<option>...], export <file> or import <file>",
            );
            return 2;
        }
    };
    match out {
        Ok(text) => {
            crate::out::print(text);
            0
        }
        Err(why) => {
            // a screen shows the answer to its change as it is
            let who = if matches!(words[0..words.len().min(1)], ["set" | "reset" | "export" | "import"]) {
                ""
            } else {
                "cockpit-tui: "
            };
            crate::out::err_line(format_args!("{who}{why}"));
            1
        }
    }
}

/// Opens this screen in a popup over the pane the caller runs in, as the menu's row does, on the
/// client that shows the pane and was used last. It does not wait: tmux draws the popup over the
/// pane, whose program goes on. What key-popup refuses it says on that client's status line.
pub fn over_this_pane() -> Result<(), String> {
    let set = |v: &str| std::env::var(v).ok().filter(|v| !v.is_empty());
    let pane = set("TMUX_PANE").ok_or("this is not in a tmux pane")?;
    let plugin = set("TMUX_COCKPIT_DIR").ok_or("TMUX_COCKPIT_DIR is not set")?;
    let said = |args: &[&str]| crate::data::tmux_said(args).map_err(|e| e.to_string());
    let window = said(&["display-message", "-p", "-t", &pane, "#{window_id}"])?;
    let shows = format!("#{{==:#{{window_id}},{}}}", window.trim());
    let fields = "#{client_activity} #{client_width} #{client_height} #{client_name}";
    let clients = said(&["list-clients", "-f", &shows, "-F", fields])?;
    let last = clients
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, ' ');
            Some((f.next()?.parse::<u64>().ok()?, [f.next()?, f.next()?, f.next()?]))
        })
        .max_by_key(|c| c.0);
    let (_, [w, h, client]) = last.ok_or("no terminal shows this panel")?;
    let scripts = Path::new(&plugin).join("scripts");
    let mode = set("COCKPIT_PANEL_MODE").unwrap_or_else(|| "auto".into());
    let mut popup = std::process::Command::new(scripts.join("key-popup"))
        .args([client, &pane, w, h, "Settings", ""])
        .arg(scripts.join("cockpit-settings"))
        .arg(format!("COCKPIT_PANEL_MODE={mode}"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("key-popup: {e}"))?;
    // it ends with the popup
    std::thread::spawn(move || popup.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Options that cockpit writes itself and that [`WRITERS`] do not name: a test finds each one the code names.
    const OWN: &str = "agent_tasks agentview asked attach_line basket basket_sent behind bill bill_file bill_mod bill_said board_wake cfg \
        cfg_any cfg_unseen cwd desc_auto desc_at desc_branch desc_by dir dir_before draft fg fmt_v job job_name job_session job_state mates \
        layout_last made numbers poll_dir poll_err poll_pid pr quiet restarted resume_dir review review_err review_queued rl_from role_auto role_by titled \
        mail sandboxed session socket spent started subs transcript turn unread unseen";
    /// The files that write most of cockpit's own options. A name in them is cockpit's.
    const WRITERS: [&str; 2] = [include_str!("../../cockpit.tmux"), include_str!("../../scripts/lib/statusbar.conf")];
    /// How the names begin that cockpit makes while it runs.
    const MADE: [&str; 5] = ["fmt_", "fleet_", "poll_pid_", "bar_set_", "bar_had_"];

    /// Whether `name`, an option with no setting, is one that cockpit writes itself.
    fn own(name: &str) -> bool {
        let Some(n) = name.strip_prefix("@cockpit_") else { return false };
        let end = |c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-';
        let written = |t: &str| {
            t.match_indices(name)
                .any(|(i, _)| t[i + name.len()..].chars().next().is_none_or(end))
        };
        let bound = n.strip_suffix("_bound").map(|k| format!("@cockpit_{k}_key"));
        bound.is_some_and(|k| ALL.iter().any(|s| s.option == k))
            || MADE.iter().any(|m| n.starts_with(m))
            || OWN.split_whitespace().any(|o| o == n)
            || WRITERS.iter().any(|t| written(t))
    }

    #[test]
    fn each_default_is_the_one_its_reader_uses() {
        // the defaults that bash and tmux use, as the plugin's files write them
        let load = include_str!("../../cockpit.tmux");
        let bar = include_str!("../../scripts/lib/statusbar.conf");
        let theme = include_str!("theme.rs");
        let mut held = Vec::new();
        for s in ALL {
            let (o, d) = (s.option, s.default);
            let written = match s.group {
                KEYS if o == "@cockpit_menu_key" => load.contains(&format!("\"\") menuk={d} ;;")),
                KEYS => load.contains(&format!("$(key {o} {d})\n")),
                // unset, the bar has a rule of its own for it, which `about` says
                COLOURS if d.is_empty() => bar.contains(&format!("#{{!=:#{{{o}}},}}")),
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
        for (o, written) in [
            (
                "@cockpit_touch",
                !bar.contains(&format!("@cockpit_touch}},{}", default("@cockpit_touch")))
                    && ["==:#{@cockpit_touch},on}", "!=:#{@cockpit_touch},off}"]
                        .iter()
                        .all(|t| bar.contains(t)),
            ),
            (
                "@cockpit_icons",
                !bar.contains(&format!("@cockpit_icons}},{}", default("@cockpit_icons")))
                    && theme.contains(&format!("_ => Self::{}(),", default("@cockpit_icons"))),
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
            ALL.iter().filter(|s| s.group == COLOURS && !s.default.is_empty()).count()
        );
        let mode = "@cockpit_panel_mode";
        assert!(bar.contains(&format!("#{{E:@cockpit_is_touch}},tablet,{}}}", default(mode))));
        held.push(mode);
        assert!(bar.contains(&format!("#{{@panestate_ctx}},{CONTEXT_FROM}}}")));
        assert!(bar.contains(&format!("#{{client_width}},{TOUCH_UNDER}}}")));
        let review = include_str!("../../scripts/lib/review-diff.sh");
        assert!(review.contains(&format!("BIGCAP=$(( {} * 1024 * 1024 ))", crate::data::gitsafe::BIGCAP >> 20)));
        assert_eq!(default("@cockpit_agents"), format!("^({})$", crate::data::KNOWN.trim()));
        held.push("@cockpit_agents");
        // tmux's own: run.sh's block of the check has a server with no config, which gives no line
        held.extend([MOUSE, STATUS, RENAME, THEME]);
        assert!(load.contains("[ \"$corners\" = square ] ||") && default("@cockpit_popup_corners") == "round");
        held.push("@cockpit_popup_corners");
        // the board's own: an unset option and the default read the same
        let mut same = |o: &'static str, read: &dyn Fn(&str) -> String| {
            assert_eq!(read(""), read(default(o)), "{o}");
            held.push(o);
        };
        same("@cockpit_layout_interval", &|v| format!("{:?}", crate::layout::every(v)));
        same("@cockpit_board_github", &|v| format!("{:?}", crate::data::github::on(v)));
        same("@cockpit_trace", &|v| format!("{:?}", crate::hook::trace::named(v)));
        same("@cockpit_switch", &|v| format!("{:?}", crate::data::accounts::is_auto(v)));
        same("@cockpit_panel_effort", &|v| format!("{:?}", Effort::read(v)));
        same("@cockpit_panel_model", &|v| format!("{:?}", app::first_model(v)));
        same("@cockpit_panel_timeout", &|v| format!("{:?}", time_limit(v)));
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
    /// The table as docs/reference/options.md has it, between its two `settings` markers.
    fn page() -> String {
        let cell = |v: &str| v.replace('|', "\\|");
        let mut out = String::new();
        let mut group = "";
        for s in ALL {
            if s.group != group {
                group = s.group;
                out.push_str(&format!(
                    "\n### {group}\n\n| option | default | does | allowed | a change counts |\n"
                ));
                out.push_str("|--------|---------|------|---------|-----------------|\n");
            }
            let default = if s.default.is_empty() {
                "unset".into()
            } else {
                format!("`{}`", cell(s.default))
            };
            let (about, allowed) = (cell(s.about), cell(&s.allowed.to_string()));
            out.push_str(&format!(
                "| `{}` | {default} | **{}.** {about} | {allowed} | {} |\n",
                s.option, s.name, s.when
            ));
        }
        out + "\n"
    }

    /// `COCKPIT_WRITE_DOCS=1` writes the table into the page.
    #[test]
    fn the_options_page_has_the_table() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/reference/options.md");
        let text = std::fs::read_to_string(&path).unwrap();
        let (before, rest) = text.split_once("<!-- settings -->\n").unwrap();
        let (has, after) = rest.split_once("<!-- /settings -->\n").unwrap();
        if std::env::var_os("COCKPIT_WRITE_DOCS").is_some() {
            std::fs::write(&path, format!("{before}<!-- settings -->\n{}<!-- /settings -->\n{after}", page())).unwrap();
        } else {
            assert!(
                has == page(),
                "the page is behind the table: COCKPIT_WRITE_DOCS=1 cargo test --manifest-path tui/Cargo.toml the_options_page"
            );
        }
        // the rows on what an option does in full name its default too
        for row in before.lines().chain(after.lines()).filter(|l| l.starts_with("| `@cockpit_")) {
            let cells: Vec<_> = row.split(" | ").collect();
            for (o, d) in cells[0].trim_start_matches("| ").split(", ").zip(cells[1].split(", ")) {
                if let Some(s) = ALL.iter().find(|s| s.option == o.trim_matches('`')) {
                    let d = if d == "unset" { "" } else { d.trim_matches('`') };
                    assert_eq!(d, s.default, "{o}");
                }
            }
        }
    }

    #[test]
    fn every_option_the_code_names_is_a_setting_or_cockpits_own() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut dirs = ["scripts", "tui/src", "mods/cockpit-events/hooks"].map(|d| root.join(d)).to_vec();
        let mut text = String::new();
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).expect("a folder of the plugin").flatten() {
                match e.path() {
                    p if p.is_dir() => dirs.push(p),
                    p => text.push_str(&std::fs::read_to_string(p).unwrap_or_default()),
                }
            }
        }
        let part = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';
        for (i, _) in text.match_indices("@cockpit_") {
            let rest = &text[i + 9..];
            let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
            // the start of a name made at run time, as @cockpit_plugin_<name>
            let whole = !rest[..end].ends_with(['_', '-']) && end > 0;
            let name = &text[i..i + 9 + end];
            assert!(
                !whole || [GLOB, RETIRED.0].contains(&name) || ALL.iter().any(|s| s.option == name) || own(name),
                "{name}"
            );
            let near: Vec<_> = meant(name).iter().map(|s| s.option).collect();
            assert!(!whole || near.is_empty(), "{name} is taken for a misspelt {near:?}");
        }
        assert_eq!(meant(&format!("@cockpit_{}", "panl_key"))[0].option, "@cockpit_panel_key");
    }
}
