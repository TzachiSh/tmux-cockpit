//! Every setting of cockpit in one table (#3119): its option, a plain name, its group, what it does, the
//! allowed values, the default, when a change counts and whether a screen may change it. `cockpit-tui
//! settings` prints it with the values now. docs/reference/cli.md, "settings".
//!
//! An option that cockpit writes itself is state, and is not here. The defaults that bash uses stay in
//! `cockpit.tmux` and `scripts/lib`, so a load needs no binary, and a test below holds the two together.
use crate::panel::request::Effort;
use std::fmt::{self, Display};

/// When a changed value counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// tmux draws with it, so with the next redraw.
    Now,
    /// At the next load of the plugin, as the reload key makes one.
    Reload,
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
    /// In words, the rule its reader uses, and what happens with a value it refuses, empty when the
    /// default counts.
    Rule(&'static str, fn(&str) -> bool, &'static str),
    /// A key, which tmux judges.
    Key,
    /// Accounts, judged with the folders on this computer.
    Accounts,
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

const ON_OFF: Allowed = Allowed::Words(&["on", "off"]);
const SWITCH: Allowed = Allowed::Rule("on, off or observe", |v| crate::hook::plugin::switch("", v).is_ok(), NO_HOOK);
const SHARE: Allowed = Allowed::Rule(
    "a whole number from 0 to 100",
    |v| crate::data::warn_line(v, 0).is_ok(),
    "nothing warns",
);
const SIZE: Allowed = Allowed::Rule("columns or rows, as 100, or a share, as 70%", size, "no popup opens");
/// What a wrong word of the hooks' own options does: agents' states stop too.
const NO_HOOK: &str = "no hook of cockpit works";
const COLOUR: Allowed = Allowed::Rule(
    "#rrggbb",
    |v| v.starts_with('#') && crate::theme::hex(v).is_some(),
    "the screens draw the default",
);
const OPEN: When = When::Next("popup");
const HOOK: When = When::Next("hook call");

const fn key(option: &'static str, name: &'static str, about: &'static str, default: &'static str) -> Setting {
    row(option, name, about, Allowed::Key, default, When::Reload).of(KEYS)
}

const fn colour(option: &'static str, name: &'static str, about: &'static str, default: &'static str) -> Setting {
    row(option, name, about, COLOUR, default, When::Now).of(COLOURS)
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
    key("@cockpit_menu_key", "Menu", "Opens the menu of the pane.", "a"),
    key("@cockpit_board_key", "Board", "Opens the board.", "w"),
    key("@cockpit_panel_key", "Panel", "Opens the panel on the pane.", "f"),
    key("@cockpit_sessions_key", "Sessions", "Opens the list of sessions.", "s"),
    key("@cockpit_jump_key", "Jump", "Goes to the next pane that waits for you.", "u"),
    key("@cockpit_review_key", "Review", "Opens the review of the pane's changes.", "r"),
    key("@cockpit_info_key", "Info", "Opens the info screen of the pane.", "i"),
    key("@cockpit_start_key", "Start an agent", "Opens the list of agents to start.", "y"),
    key("@cockpit_move_key", "Move", "Moves the pane to another window.", "M"),
    key("@cockpit_fullscreen_key", "Full screen", "Hides the bar and the borders, and shows them again.", "e"),
    key("@cockpit_reload_key", "Reload", "Loads the tmux config and cockpit again.", "R"),

    row("@cockpit_statusbar", "Cockpit's bar", "Cockpit's status bar, borders and window names. Off keeps your own.", ON_OFF, "on", When::Reload).of(LOOK),
    row("@cockpit_touch", "Touch bar", "The bar with bigger places to tap. Auto shows it on a window under 100 columns.", Allowed::Words(&["on", "off", "auto"]), "auto", When::Now).of(LOOK),
    row("@cockpit_icons", "Icons in the bar", "The signs the bar draws.", Allowed::Words(&["unicode", "ascii", "nerd"]), "unicode", When::Now).of(LOOK),
    row("@cockpit_glyphs", "Icons on the screens", "The signs and borders of the board, the panel and the popups.", Allowed::Words(&["unicode", "ascii", "nerd"]), "unicode", OPEN).of(LOOK),
    row("@cockpit_agents", "Agents", "The commands that count as an agent.", Allowed::Rule("^(a|b|c)$, each a command's name", agents, "cockpit's own list counts"), "^(claude|codex|aider|cursor|opencode|gemini|crush)$", When::Reload).of(LOOK),

    row("@cockpit_popup_width", "Popup width", "How wide a popup is. The board has a width of its own.", SIZE, "70%", OPEN).of(WINDOWS),
    row("@cockpit_popup_height", "Popup height", "How high a popup is.", SIZE, "70%", OPEN).of(WINDOWS),
    row("@cockpit_board_window", "Board in a window", "Keeps the board in a window of its own, not in a popup.", ON_OFF, "off", When::Reload).of(WINDOWS),
    row("@cockpit_board_return", "Back to the board", "Brings the board back after an action that left it.", ON_OFF, "on", When::Next("action")).of(WINDOWS),
    row("@cockpit_review_window", "Review in a window", "Opens a review in a window of its own, not in a popup.", ON_OFF, "off", When::Reload).of(WINDOWS),
    row("@cockpit_md_view", "Cockpit's viewer", "Shows a clicked file in cockpit's viewer. Off opens it in the editor.", ON_OFF, "on", When::Next("click")).of(WINDOWS),
    row("@cockpit_editor", "Editor", "The command that opens a file. Unset, it is VS Code, else $VISUAL, else $EDITOR.", Allowed::Rule("a shell command, run as it is written", |_| true, ""), "", When::Next("file")).of(WINDOWS).change(Change::AfterShowing),

    row("@cockpit_panel_mode", "Panel layout", "Pc has keys, tablet has places to tap. Auto is tablet under Termux.", Allowed::Rule("auto, pc or tablet", |v| crate::panel::tablet_mode(Some(v), false).is_ok(), ""), "auto", When::Reload).of(PANEL),
    row("@cockpit_panel_effort", "Panel effort", "How hard the panel's Claude thinks. More costs more.", Allowed::Rule("low, medium, high, xhigh or max", |v| Effort::named(v).is_some(), ""), "medium", When::Next("panel")).of(PANEL),
    row("@cockpit_panel_history_keep", "Prompts kept", "How many written prompts the panel keeps. A lower number deletes the oldest.", Allowed::Rule("a whole number from 1", kept, "none is deleted"), "50", When::Next("panel")).of(PANEL),

    row("@cockpit_switch", "Switch accounts", "Who moves a pane to another account at a limit. Key is you, on the board. Auto is cockpit.", Allowed::Rule("key or auto", |v| crate::data::accounts::is_auto(v).is_ok(), "no account is switched"), "key", When::Next("limit")).of(ACCOUNTS),
    row("@cockpit_pool", "Accounts to switch to", "The accounts a switch may use, the first one first. Unset, no pane is switched.", Allowed::Accounts, "", When::Next("switch")).of(ACCOUNTS),
    row("@cockpit_warn_5h", "Warn at, 5 hours", "The percent left of the 5-hour limit from which the board warns.", SHARE, "10", When::Next("board")).of(ACCOUNTS),
    row("@cockpit_warn_7d", "Warn at, week", "The percent left of the weekly limit from which the board warns.", SHARE, "3", When::Next("board")).of(ACCOUNTS),

    row("@cockpit_layout_interval", "Save every", "The minutes between two timed saves of the layout.", Allowed::Rule("1 to 999999, or off", |v| crate::layout::every(v).is_ok(), "no timed save runs"), "15", When::Next("check of the poller")).of(LAYOUTS),
    row("@cockpit_layout_keep", "Saves kept", "How many layout saves stay. A lower number deletes the oldest.", Allowed::Rule("a whole number from 1", kept, "no layout is saved"), "50", When::Next("save")).of(LAYOUTS),

    row("@cockpit_bg_poll", "Background check", "The seconds between two looks at background agents. Off also stops the timed layout saves, and ends at a reload.", Allowed::Rule("a whole number from 1, or off", |v| crate::poll::every(v).is_some(), ""), "10", When::Next("check of the poller")).of(BACKGROUND),
    row("@cockpit_rewake_cap", "Goal turns", "How many times in a row an active goal may send Claude on before the turn ends. 0 is no limit.", Allowed::Rule("a whole number of up to 9 digits", |v| crate::hook::plugins::review_gate::count(v).is_some(), ""), "10", When::Next("end of a turn")).of(BACKGROUND),
    row("@cockpit_trace", "Hook trace", "Which hook calls leave a line in the trace.", Allowed::Rule("on, off or errors", |v| crate::hook::trace::named(v).is_ok(), NO_HOOK), "errors", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_pane-state", "Hook: state", "Writes what each agent does. Off, no pane shows its state.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_session", "Hook: session", "Writes each pane's session, folder and name.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_subagent-log", "Hook: subagents", "Keeps the list of a session's subagents.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_wake", "Hook: wake", "Tells the board and the poller at once that something changed.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_review-gate", "Hook: review", "Hands a waiting review to Claude at the end of its turn.", SWITCH, "on", HOOK).of(BACKGROUND),
    row("@cockpit_plugin_writes", "Hook: files", "Keeps the list of files a session wrote.", SWITCH, "on", HOOK).of(BACKGROUND),

    row("@cockpit_tui_fetch", "Download at a load", "Downloads cockpit's program at each load when it is missing or old.", ON_OFF, "off", When::Reload).of(DOWNLOAD).change(Change::Never),
    row("@cockpit_tui_version", "Version to download", "The release to download. Unset, it is the one this cockpit needs.", Allowed::Rule("a release tag, as cockpit-tui-v1.2.3", tag, "nothing is downloaded"), "", When::Next("download")).of(DOWNLOAD).change(Change::Never),

    colour("@thm_bg", "Background", "Behind the bar.", "#16181d"),
    colour("@thm_fg", "Text", "Text.", "#e6e4df"),
    colour("@thm_surface", "Raised", "The current tab, menus and popups.", "#2a2f3a"),
    colour("@thm_dim", "Quiet text", "Other tabs, the path, and idle.", "#9097a3"),
    colour("@thm_accent", "Accent", "The session's name, the branch and the active border.", "#6cb6ff"),
    colour("@thm_needs", "Needs you", "An agent that waits for you.", "#ff5f6d"),
    colour("@thm_error", "Error", "An agent that failed.", "#ff9e3d"),
    colour("@thm_running", "Running", "An agent that works.", "#e6c84f"),
    colour("@thm_done", "Done", "An agent that is done.", "#5fd38d"),
    colour("@thm_review", "Review", "A review that waits.", "#5fd3d3"),
    colour("@thm_sel", "Selected row", "Behind the selected row of a list.", "#3a4252"),
    colour("@thm_faint", "Lines", "Frames and lines, never text.", "#717885"),
    colour("@thm_bg_light", "Background, light", "The same on a light terminal.", "#f7f7f5"),
    colour("@thm_fg_light", "Text, light", "The same on a light terminal.", "#1b1e24"),
    colour("@thm_surface_light", "Raised, light", "The same on a light terminal.", "#e1e5ec"),
    colour("@thm_dim_light", "Quiet text, light", "The same on a light terminal.", "#5c626c"),
    colour("@thm_accent_light", "Accent, light", "The same on a light terminal.", "#0a5fc2"),
    colour("@thm_needs_light", "Needs you, light", "The same on a light terminal.", "#c4122f"),
    colour("@thm_error_light", "Error, light", "The same on a light terminal.", "#9a4c00"),
    colour("@thm_running_light", "Running, light", "The same on a light terminal.", "#806200"),
    colour("@thm_done_light", "Done, light", "The same on a light terminal.", "#1d7439"),
    colour("@thm_review_light", "Review, light", "The same on a light terminal.", "#00737a"),
    colour("@thm_sel_light", "Selected row, light", "The same on a light terminal.", "#c8d1df"),
    colour("@thm_faint_light", "Lines, light", "The same on a light terminal.", "#7c828c"),
];

/// The default of `option`, empty for one that is no setting.
pub fn default(option: &str) -> &'static str {
    ALL.iter().find(|s| s.option == option).map_or("", |s| s.default)
}

impl Display for Allowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Allowed::Words([rest @ .., last]) => write!(f, "{} or {last}", rest.join(", ")),
            Allowed::Words([]) => Ok(()),
            Allowed::Rule(words, ..) => f.write_str(words),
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
            When::Next(what) => write!(f, "at the next {what}"),
        }
    }
}

/// The table as `cockpit-tui settings` prints it, `now` each setting's value as tmux has it, in the order of
/// [`ALL`], empty when unset. A `*` marks a value that is not the default. A value is the user's text, so it is
/// drawn as [`clean`](crate::pick::clean) leaves it.
fn text(now: &[String]) -> String {
    let mut out = String::new();
    let mut group = "";
    for (s, now) in ALL.iter().zip(now) {
        if s.group != group {
            let gap = if group.is_empty() { "" } else { "\n" };
            out.push_str(&format!("{gap}{}\n", s.group));
            group = s.group;
        }
        let or_unset = |v: &str| if v.is_empty() { "unset".to_string() } else { crate::pick::clean(v) };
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

/// How many to keep, by the rule of both readers.
fn kept(v: &str) -> bool {
    crate::store::keep_count("", "", v, 1).is_ok()
}

/// A popup's size, as `popup_cells` in scripts/lib/fmt.sh takes it: a whole number, or one with a `%`.
fn size(v: &str) -> bool {
    crate::data::agents::all_digits(v.strip_suffix('%').unwrap_or(v))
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

/// The form of a release's tag. Whether it is new enough is `tui-fetch`'s to say, as the floor is the plugin's.
fn tag(v: &str) -> bool {
    let parts = v.strip_prefix("cockpit-tui-v").map(|n| n.split('.').collect::<Vec<_>>());
    parts.is_some_and(|p| p.len() == 3 && p.iter().all(|n| crate::data::agents::all_digits(n)))
}

/// The list the formats match, which a load makes from [`AGENTS`].
const GLOB: &str = "@cockpit_agents_glob";
const AGENTS: &str = "@cockpit_agents";

/// Options that cockpit writes itself and that [`WRITERS`] do not name: a test finds each one the code names.
const OWN: &str = "agentview attach_line basket basket_sent bg bg_ids bill bill_file bill_mod bill_said board_wake cfg \
    cfg_any cfg_unseen cwd desc_auto desc_branch desc_by dir dir_before draft fg fmt_v job job_name job_session job_state \
    layout_last made poll_dir poll_err poll_pid restarted resume_dir review review_err review_queued role_auto role_by \
    sandboxed session spent started subs transcript";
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
}

/// What is wrong in `set`, every global option with its value. `refuses` is whether tmux knows no key of that
/// name, and `pool` why the accounts of a `@cockpit_pool` cannot be used.
fn wrong(set: &[(String, String)], refuses: impl Fn(&str) -> bool, pool: impl Fn(&str) -> Option<String>) -> Vec<Found> {
    let now = |o: &str| set.iter().find(|(n, _)| n == o).map_or("", |(_, v)| v.as_str());
    let mut found = Vec::new();
    let mut add = |fails, option: &str, wrong: String, right: String| {
        found.push(Found {
            fails,
            option: option.into(),
            wrong,
            right,
        });
    };
    // prefix b, the branch popup, has no option
    let mut keys = vec![("cockpit's branch popup", "b".to_string())];
    for s in ALL {
        let v = now(s.option);
        let is = |then: &str| format!("is {v:?}, so {then}");
        let default = format!("it counts as {}", s.default);
        let use_ = || format!("use {}", s.allowed);
        match s.allowed {
            Allowed::Key => {
                // `\\;` is how tmux.conf writes the key ;
                let k = if v.is_empty() { s.default } else { v };
                let k = k.strip_suffix("\\;").map_or(k.to_string(), |k| format!("{k};"));
                if k != "off" && k != s.default && refuses(&k) {
                    add(false, s.option, is("no key opens it"), use_());
                } else if k != "off" {
                    if let Some((other, _)) = keys.iter().find(|(_, held)| *held == k) {
                        let wrong = format!("is on {k:?}, as {other} is, so only one of them works");
                        add(false, s.option, wrong, "give one of them another key".into());
                    }
                    keys.push((s.option, k));
                }
            }
            _ if v.is_empty() => {}
            Allowed::Words(words) if !words.contains(&v) => add(false, s.option, is(&default), use_()),
            Allowed::Rule(_, takes, then) if !takes(v) => {
                let then = if then.is_empty() { default.as_str() } else { then };
                add(then == NO_HOOK, s.option, is(then), use_());
            }
            Allowed::Accounts => {
                if let Some(why) = pool(v) {
                    add(false, s.option, format!("is refused, so no account is switched: {why}"), use_());
                }
            }
            _ => {}
        }
    }
    // each load writes both, so another list in its place was set by hand
    let (glob, made) = (now(GLOB), now("@cockpit_agents_made"));
    if !glob.is_empty() && glob != made {
        add(
            false,
            GLOB,
            "was set by hand, and each load overwrites it".into(),
            format!("set {AGENTS}, and reload"),
        );
    }
    for (name, _) in set.iter().filter(|(n, _)| n.starts_with("@cockpit_")) {
        if name != GLOB && !ALL.iter().any(|s| s.option == name) && !own(name) {
            let near = ALL.iter().min_by_key(|s| apart(name, s.option)).map_or("", |s| s.option);
            let shown = crate::pick::clean(name);
            add(
                false,
                &shown,
                "is no setting of cockpit, so it does nothing".into(),
                format!("the nearest is {near}"),
            );
        }
    }
    found
}

/// `cockpit-tui settings check`'s lines: `warn` or `fail`, the option, what is wrong and what to do, split by tabs.
fn check() -> Result<String, String> {
    let set = crate::data::every_global()?;
    let refuses = |k: &str| {
        let k = crate::branch::semi_esc(k.into());
        // with no such key it says so. A key with nothing on it is `unknown key`, and tmux knows it
        crate::data::tmux_said(&["list-keys", "-T", "prefix", &k]).is_err_and(|e| e.to_string().contains("invalid key"))
    };
    let pool = |v: &str| crate::data::accounts::pool(v, &crate::data::accounts::listed()).err();
    let line = |f: Found| {
        let level = if f.fails { "fail" } else { "warn" };
        format!("{level}\t{}\t{}\t{}\n", f.option, f.wrong, f.right)
    };
    Ok(wrong(&set, refuses, pool).into_iter().map(line).collect())
}

/// `cockpit-tui settings`: 0 with the table on stdout. `settings check`: 0 with a line for each wrong value, two
/// keys on one letter and an option that no setting has, and none when all is right. 1 with tmux's words on stderr
/// when it did not give the values, 2 for another argument.
pub fn main(args: &[String]) -> i32 {
    let out = match args {
        [] => {
            let options = ALL.map(|s| s.option);
            // the error names each option asked for, and that is every one
            crate::data::global_options(&options)
                .map(|now| text(&now))
                .map_err(|why| why.replace(&options.join(", "), "settings"))
        }
        [word] if word == "check" => check(),
        _ => {
            crate::out::err_line("cockpit-tui: settings takes no argument, or check");
            return 2;
        }
    };
    match out {
        Ok(text) => {
            crate::out::print(text);
            0
        }
        Err(why) => {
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
        }
        assert_eq!(default("@cockpit_agents"), format!("^({})$", crate::data::KNOWN.trim()));
        // the board's own: an unset option and the default read the same
        let same = |o: &str, read: &dyn Fn(&str) -> String| assert_eq!(read(""), read(default(o)), "{o}");
        same("@cockpit_layout_interval", &|v| format!("{:?}", crate::layout::every(v)));
        same("@cockpit_trace", &|v| format!("{:?}", crate::hook::trace::named(v)));
        same("@cockpit_switch", &|v| format!("{:?}", crate::data::accounts::is_auto(v)));
        same("@cockpit_panel_effort", &|v| format!("{:?}", Effort::read(v)));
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
        }
    }
    /// The table as docs/reference/options.md has it, between the heading and the next one.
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
                !whole || name == GLOB || ALL.iter().any(|s| s.option == name) || own(name),
                "{name}"
            );
        }
        assert!(["panl_key", "board"].iter().all(|n| !own(&format!("@cockpit_{n}"))));
    }
}
