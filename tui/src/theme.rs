//! The colour roles and the glyph tier, read once at startup. tmux downgrades
//! colour per attached client, so there is no 16 tier and no terminal query:
//! in a popup tmux answers neither OSC 11 nor DSR 996 (#240).
use crate::data::{State, clean_option_of, log, tmux_said};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use std::sync::LazyLock;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub label: Color,
    pub value: Color,
    pub quote: Color,
    pub meta: Color,
    pub accent: Color,
    pub needs: Color,
    pub error: Color,
    pub running: Color,
    /// How long a turn is quiet, and what still runs behind one.
    pub behind: Color,
    pub done: Color,
    /// the review mark: ◆ must not share "working" yellow with ●
    pub sky: Color,
    /// frames, rules, separators, and of text the file names git ignores and the account names not checked
    /// yet (@thm_faint, 3:1)
    pub faint: Color,
    /// behind the text marked in the panel and the lines selected in the viewer (@thm_sel)
    pub sel: Color,
    pub code: Code,
    pub g: Glyphs,
}

/// The colours of code in the viewer and the panel (@thm_code_*). They are Catppuccin's, Macchiato in the dark
/// and Latte in the light, but for the light comment, which is darker. Some hold less than 4.5:1.
#[derive(Clone, Copy, PartialEq)]
pub struct Code {
    pub text: Color,
    pub keyword: Color,
    pub string: Color,
    pub number: Color,
    pub comment: Color,
}

/// The @thm option of each field: the plugin's palette, shared with the status line. The light set is
/// `<option>_light`, and [`crate::settings`] has both defaults. Must-read text is fg or dim, and dim
/// holds 4.5:1 on bg; faint (3:1) is for what [`Theme::faint`] lists.
const ROLES: [&str; 18] = [
    "@thm_dim",     // label
    "@thm_fg",      // value
    "@thm_fg",      // quote
    "@thm_dim",     // meta
    "@thm_accent",  // accent
    "@thm_needs",   // needs
    "@thm_error",   // error
    "@thm_running", // running
    "@thm_done",    // done
    "@thm_review",  // sky
    "@thm_faint",   // faint
    "@thm_sel",     // sel
    "@thm_code_text",
    "@thm_code_keyword",
    "@thm_code_string",
    "@thm_code_number",
    "@thm_code_comment",
    "@thm_behind", // behind
];

/// The sign of what an agent does, one or two cells, by the word that the part over the list has for it.
pub struct Act {
    pub words: &'static [&'static str],
    sign: &'static str,
    ascii: &'static str,
    pub means: &'static str,
}

const fn act(words: &'static [&'static str], sign: &'static str, ascii: &'static str, means: &'static str) -> Act {
    Act { words, sign, ascii, means }
}

/// What a command in the background is called among the [`ACTS`].
pub const BACKGROUND: &str = "Background";

/// Every sign of an action, for the rows and the help. A call of another tool has none.
pub const ACTS: [Act; 12] = [
    act(&["Read"], "◫", "=", "Read: reads a file"),
    act(&["Edit", "Write"], "✎◫", "e=", "Edit or Write: changes a file, or writes a new one"),
    act(&["Search"], "⌕◫", "/=", "Search: searches in files"),
    act(&["Web"], "⌕⊛", "/#", "Web: searches the web"),
    act(&["Page"], "⊛", "#", "Page: opens a web page"),
    act(&["Run"], ">_", ">_", "Run: runs a command now"),
    act(&[BACKGROUND], ">", ">", "a command still runs in the background"),
    act(&["Skill"], "★", "s", "Skill: uses a skill"),
    act(&["MCP"], "⇄", "%", "MCP: uses a tool of an MCP server"),
    act(&["Message"], "✉→", "m>", "Message: writes to another agent"),
    act(&["Agent"], "♙", "&", "Agent: a subagent or a teammate works for it"),
    act(&["Thinks"], "✻", "t", "Thinks: between two actions"),
];

/// The seconds after the end of a turn at which the circle of an agent that left something running is half, and then empty, from the lines of
/// scripts/lib/statusbar.conf that the tabs and borders go by. The board's test fails
/// when a line there has another form.
pub static SINCE: LazyLock<[u64; 2]> = LazyLock::new(|| {
    let conf = include_str!("../../scripts/lib/statusbar.conf");
    ["half", "empty"].map(|step| {
        let line = format!("set -g @cockpit_{step}_from ");
        let secs = conf.lines().find_map(|l| l.strip_prefix(&line)?.parse().ok());
        secs.expect("statusbar.conf has the seconds of each circle")
    })
});

/// The line of a client that draws the light set. `@cockpit_light` (statusbar.conf) says it, as tmux picks the set.
const LIGHT: &str = "light=#{E:@cockpit_light}";

fn no_colour() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
}

/// The colour of the 256 nearest to `c`, for a program that draws our text and turns a 24-bit colour
/// into one of them itself, as Claude Code does with a less near one (#3238): `@thm_needs`, a red,
/// becomes a pink there. None for no colour.
pub fn near(c: Color) -> Option<u8> {
    let Color::Rgb(r, g, b) = c else { return None };
    let rgb = [r, g, b].map(i32::from);
    // 16 to 231 are a cube of these steps, and 232 to 255 the greys 8, 18, and on to 238
    let steps = [0, 95, 135, 175, 215, 255];
    let cube = (0..216u8).map(|n| (16 + n, [n / 36, n / 6 % 6, n % 6].map(|i| steps[usize::from(i)])));
    let grey = (0..24u8).map(|n| (232 + n, [8 + 10 * i32::from(n); 3]));
    let far = |x: &[i32; 3]| -> i32 { x.iter().zip(rgb).map(|(a, b)| (a - b).pow(2)).sum() };
    cube.chain(grey).min_by_key(|(_, x)| far(x)).map(|(n, _)| n)
}

pub(crate) fn hex(s: &str) -> Option<Color> {
    let h = s.trim().trim_matches('"').trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

/// How `text` stands out from `fill`: 1 not at all, 21 the most. Text needs 4.5.
fn contrast(text: Color, fill: Color) -> f64 {
    let light = |c: Color| {
        let Color::Rgb(r, g, b) = c else { return 0.0 };
        let part = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b) + 0.05
    };
    let (a, b) = (light(text), light(fill));
    a.max(b) / a.min(b)
}

/// The text for a cell filled with a colour the person can set: black or white, never under 4.5.
fn ink(fill: Color) -> Color {
    let (black, white) = (Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255));
    if contrast(black, fill) > contrast(white, fill) {
        black
    } else {
        white
    }
}

impl Theme {
    /// One tmux call, once per process, read by [`Theme::from_said`].
    pub fn load() -> Self {
        if no_colour() {
            return Self::from_said("");
        }
        // A bare display-message in a popup resolves the most recently active
        // client (the one whose key or click opened the popup). 3.8 prints it
        // empty with no client; were it ever to fail, the roles are read again
        // without it, so only the light set is lost (dark), never the roles.
        // When that read fails too, every role takes its shipped colour, and
        // the log says so once (#1854).
        let roles = ["show-options", "-g"];
        let client = [";", "display-message", "-p", LIGHT];
        let opts = tmux_said(&[&roles[..], &client[..]].concat())
            .or_else(|_| tmux_said(&roles))
            .unwrap_or_else(|said| {
                log(&format!("tmux gave no theme options: {said}; the shipped colours are in use"));
                String::new()
            });
        Self::from_said(&opts)
    }

    /// The tmux format of the lines [`Theme::from_said`] reads for the roles `opts`, for a caller that
    /// has a tmux call of its own.
    pub fn ask(opts: &[&str]) -> String {
        let role = |o: &&str| format!("\n{o} {}\n{o}_light {}", clean_option_of(o), clean_option_of(&format!("{o}_light")));
        let roles: String = opts.iter().map(role).collect();
        format!("{LIGHT}{roles}")
    }

    /// The theme of `opts`, lines as show-options prints them, and [`LIGHT`]'s among them, without
    /// which the set is the dark one. A role without a line takes its shipped colour.
    pub fn from_said(opts: &str) -> Self {
        if no_colour() {
            return Self {
                g: Glyphs::from_env(),
                ..Self::no_color()
            };
        }
        let light = opts.lines().any(|l| l == "light=1");
        let mut c = [Color::Reset; ROLES.len()];
        for (i, opt) in ROLES.iter().enumerate() {
            let name = if light { format!("{opt}_light") } else { opt.to_string() };
            let set = opts.lines().find_map(|l| l.strip_prefix(&name)?.strip_prefix(' '));
            c[i] = set
                .and_then(hex)
                .or_else(|| hex(crate::settings::default(&name)))
                .unwrap_or(Color::Reset);
        }
        Self {
            g: Glyphs::from_env(),
            ..Self::from_roles(c)
        }
    }

    fn from_roles(c: [Color; ROLES.len()]) -> Self {
        Self {
            label: c[0],
            value: c[1],
            quote: c[2],
            meta: c[3],
            accent: c[4],
            needs: c[5],
            error: c[6],
            running: c[7],
            behind: c[17],
            done: c[8],
            sky: c[9],
            faint: c[10],
            sel: c[11],
            code: Code {
                text: c[12],
                keyword: c[13],
                string: c[14],
                number: c[15],
                comment: c[16],
            },
            g: Glyphs::unicode(),
        }
    }

    /// The test fixture: the shipped defaults with no tmux read, so a snapshot
    /// never moves with the user's palette.
    pub fn fixed() -> Self {
        let mut c = [Color::Reset; ROLES.len()];
        for (i, opt) in ROLES.iter().enumerate() {
            c[i] = hex(crate::settings::default(opt)).unwrap_or(Color::Reset);
        }
        Self::from_roles(c)
    }

    /// NO_COLOR, honoured in-app: crossterm's own support emits an empty SGR that
    /// also drops bold, dim and reverse, which the colourless fallback relies on.
    pub fn no_color() -> Self {
        Self::from_roles([Color::Reset; ROLES.len()])
    }

    /// The lit button, filled with the accent colour. With no colour it is reversed.
    pub fn lit(&self) -> Style {
        let st = match self.accent {
            Color::Reset => Style::new().add_modifier(Modifier::REVERSED),
            fill => Style::new().fg(ink(fill)).bg(fill),
        };
        st.add_modifier(Modifier::BOLD)
    }

    /// What stands before the lit button's name. The fill says it is lit, and with no colour this does too.
    pub fn lit_mark(&self) -> &'static str {
        if self.accent == Color::Reset { self.g.lit } else { " " }
    }

    /// The colour of a context or a limit with `used` percent used, and of its number.
    pub fn limit(&self, used: u8, low: bool) -> Color {
        match (used, low) {
            (100.., _) => self.needs,
            (_, true) => self.error,
            _ => self.running,
        }
    }

    /// [`Theme::sign`] where nothing but the state is known.
    pub fn glyph(&self, state: State) -> (&'static str, Color) {
        self.sign(state, None)
    }

    /// The sign of an agent's state and its color, the same in every list. What still runs behind a
    /// turn empties its circle with `since`, the seconds the agent is quiet ([`crate::data::Pane::began`]).
    pub fn sign(&self, state: State, since: Option<u64>) -> (&'static str, Color) {
        match state {
            State::Behind => (
                self.g.since[SINCE.iter().filter(|s| since.is_some_and(|n| n >= **s)).count()],
                self.behind,
            ),
            State::NeedsInput => (self.g.needs, self.needs),
            State::Error => (self.g.error, self.needs),
            State::Running => (self.g.running, self.running),
            State::Done => (self.g.done, self.done),
            State::Unknown => (self.g.idle, self.meta),
        }
    }

    /// The dim shade of `c`, for a sign that blinks: halfway to the faintest colour of the set, so it is never gone.
    pub fn dim(&self, c: Color) -> Style {
        match (c, self.faint) {
            (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) => {
                let half = |a: u8, b: u8| a.midpoint(b);
                Style::new().fg(Color::Rgb(half(r, x), half(g, y), half(b, z)))
            }
            _ => Style::new().fg(c).add_modifier(Modifier::DIM),
        }
    }

    pub fn review_mark(&self, review: &str) -> (&'static str, Color) {
        match review {
            "pending" => (self.g.review_pending, self.accent),
            "sent" | "pasted" => (self.g.review_sent, self.meta),
            _ => (" ", self.meta),
        }
    }
}

/// The glyph tier. `ascii` swaps borders too, since `BorderType::Plain` is
/// box-drawing; its ellipsis is three cells, which every budget subtracts.
#[derive(Clone, Copy, PartialEq)]
pub struct Glyphs {
    /// Prints nothing but ASCII, the panel's key names included.
    pub ascii: bool,
    pub needs: &'static str,
    pub error: &'static str,
    pub running: &'static str,
    /// What still runs behind a turn, by how long the agent is quiet ([`SINCE`]).
    pub since: [&'static str; 3],
    pub done: &'static str,
    pub idle: &'static str,
    /// #301: an agent whose process is gone; the board's, never a hook state
    pub ended: &'static str,
    /// before how many messages of other agents wait
    pub mail: &'static str,
    pub review_pending: &'static str,
    /// an open panel
    pub panel: &'static str,
    pub review_sent: &'static str,
    /// The agent whose pane the list was opened from.
    pub here: &'static str,
    pub active: &'static str,
    /// The lit button's mark.
    pub lit: &'static str,
    /// Around the name of a place in a text.
    pub place: [&'static str; 2],
    /// After the name of a button that opens a list.
    pub opens: &'static str,
    pub ellipsis: &'static str,
    pub dot: &'static str,
    pub dash: &'static str,
    pub up: &'static str,
    pub down: &'static str,
    pub plain: border::Set<'static>,
    pub thick: border::Set<'static>,
    pub round: border::Set<'static>,
    pub warn: &'static str,
    pub arrow: &'static str,
    pub ndash: &'static str,
    /// The cells of [`Glyphs::bar`]: a whole cell of what is used, a half one, and the track, as
    /// claude-swap draws its bar (tui/widgets.py).
    pub bar_fill: &'static str,
    pub bar_half: &'static str,
    pub bar_track: &'static str,
    /// A quantity bar's cells (the question window, #1505): `eighths[k]` is a cell holding k
    /// eighths, so `eighths[8]` is a whole one. The ascii tier draws whole cells only.
    pub eighths: [&'static str; 9],
    /// The text box's cursor, one cell wide in both tiers.
    pub cursor: &'static str,
    pub spin: &'static [&'static str],
    pub key_tab: &'static str,
    pub key_backtab: &'static str,
    pub key_bksp: &'static str,
    pub key_left: &'static str,
    pub key_right: &'static str,
    pub key_updown: &'static str,
    /// Both arrows to the sides, in a hint.
    pub key_sides: &'static str,
    /// The flow renderer's marks (#935), with `plain` for its box, lifelines,
    /// solid shafts and frames: a failed and a needs step, a step claimed done
    /// with no citation (#1611), a dashed shaft, the filled and the open arrow
    /// heads each way and a cross head (#1532), a self step's turn and return,
    /// a note, what a control character left in a drawn line becomes, and a
    /// frame divider's ends and a lifeline crossing a frame's rule (#1536).
    pub step_failed: &'static str,
    pub step_needs: &'static str,
    pub claimed: &'static str,
    pub dashed: &'static str,
    pub head_right: &'static str,
    pub head_left: &'static str,
    pub open_right: &'static str,
    pub open_left: &'static str,
    pub head_cross: &'static str,
    pub self_turn: &'static str,
    pub self_back: &'static str,
    pub note: &'static str,
    pub replacement: &'static str,
    pub frame_tee_left: &'static str,
    pub frame_tee_right: &'static str,
    pub frame_cross: &'static str,
}

const ASCII_PLAIN: border::Set = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

const ASCII_THICK: border::Set = border::Set {
    top_left: "#",
    top_right: "#",
    bottom_left: "#",
    bottom_right: "#",
    vertical_left: "#",
    vertical_right: "#",
    horizontal_top: "=",
    horizontal_bottom: "=",
};

impl Glyphs {
    /// The sign of the action `word`, empty for one that has none.
    pub fn act(&self, word: &str) -> &'static str {
        ACTS.iter().find(|a| a.words.contains(&word)).map_or("", |a| self.sign(a))
    }

    pub fn sign(&self, act: &Act) -> &'static str {
        if self.ascii { act.ascii } else { act.sign }
    }

    /// The bar of a context or a limit in `n` cells: the part for the `used` percent, down to half a cell, and
    /// the free part. So it is full at 100 alone.
    pub fn bar(&self, used: u8, n: usize) -> (String, String) {
        let halves = usize::from(used.min(100)) * n * 2 / 100;
        let half = if halves % 2 == 1 { self.bar_half } else { "" };
        (
            self.bar_fill.repeat(halves / 2) + half,
            self.bar_track.repeat(n - halves.div_ceil(2)),
        )
    }

    pub fn from_env() -> Self {
        Self::of(&std::env::var("COCKPIT_GLYPHS").unwrap_or_default())
    }

    /// The tier `@cockpit_icons` names. Its `nerd` is for tmux's own icons, and draws the default here.
    pub fn of(icons: &str) -> Self {
        match icons {
            "ascii" => Self::ascii(),
            _ => Self::unicode(),
        }
    }

    pub const fn unicode() -> Self {
        Self {
            ascii: false,
            needs: "!",
            error: "✕",
            running: "●",
            since: ["●", "◑", "○"],
            done: "✓",
            idle: "·",
            ended: "–",
            mail: "✉",
            review_pending: "◆",
            review_sent: "↵",
            panel: "▣",
            here: "←",
            active: "▎",
            lit: "▸",
            place: ["‹", "›"],
            opens: "▾",
            ellipsis: "…",
            dot: "·",
            dash: "—",
            up: "▲",
            down: "▼",
            plain: border::PLAIN,
            thick: border::THICK,
            round: border::ROUNDED,
            warn: "⚠",
            arrow: "→",
            ndash: "–",
            bar_fill: "━",
            bar_half: "╸",
            bar_track: "─",
            eighths: ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"],
            cursor: "▏",
            spin: &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
            key_tab: "⇥",
            key_backtab: "⇧⇥",
            key_bksp: "⌫",
            key_left: "←",
            key_right: "→",
            key_updown: "↑↓",
            key_sides: "←→",
            step_failed: "✗",
            step_needs: "!",
            claimed: "?",
            dashed: "┄",
            head_right: "▶",
            head_left: "◀",
            open_right: "▷",
            open_left: "◁",
            head_cross: "✕",
            self_turn: "╮",
            self_back: "↩",
            note: "↳",
            replacement: "\u{FFFD}",
            frame_tee_left: "├",
            frame_tee_right: "┤",
            frame_cross: "┼",
        }
    }

    pub const fn ascii() -> Self {
        Self {
            ascii: true,
            needs: "!",
            error: "x",
            running: "@",
            since: ["@", "o", "."],
            done: "+",
            idle: "-",
            ended: "~",
            mail: "m",
            review_pending: "*",
            review_sent: "<",
            panel: "P",
            here: "<-",
            active: ">",
            lit: ">",
            place: ["<", ">"],
            opens: "v",
            ellipsis: "...",
            dot: ".",
            dash: "-",
            up: "^",
            down: "v",
            plain: ASCII_PLAIN,
            thick: ASCII_THICK,
            round: ASCII_PLAIN,
            warn: "!",
            arrow: "->",
            ndash: "-",
            bar_fill: "=",
            bar_half: "-",
            bar_track: ".",
            eighths: ["", "", "", "", "", "", "", "", "#"],
            cursor: "|",
            spin: &["|", "/", "-", "\\"],
            key_tab: "tab",
            key_backtab: "S-tab",
            key_bksp: "bksp",
            key_left: "left",
            key_right: "right",
            key_updown: "up/dn",
            key_sides: "left/right",
            step_failed: "x",
            step_needs: "!",
            claimed: "?",
            dashed: ".",
            head_right: ">",
            head_left: "<",
            open_right: ")",
            open_left: "(",
            head_cross: "x",
            self_turn: "+",
            self_back: "<",
            note: ">",
            replacement: "?",
            frame_tee_left: "+",
            frame_tee_right: "+",
            frame_cross: "+",
        }
    }

    /// `s`, worded with the unicode dot and ellipsis, in this tier's signs.
    pub fn words(&self, s: &str) -> String {
        s.replace('·', self.dot).replace('…', self.ellipsis)
    }

    /// Right truncation: the head identifies a title. Budgets subtract the
    /// ellipsis's own width, three cells in the ascii tier.
    pub fn trunc(&self, s: &str, w: usize) -> String {
        if s.width() <= w {
            return s.to_string();
        }
        let e = self.ellipsis.width();
        if w <= e {
            return head(s, w);
        }
        format!("{}{}", head(s, w - e), self.ellipsis)
    }

    /// Left truncation: the tail identifies a path or a `repo⑂branch`.
    pub fn trunc_left(&self, s: &str, w: usize) -> String {
        if s.width() <= w {
            return s.to_string();
        }
        let e = self.ellipsis.width();
        if w <= e {
            return head(s, w);
        }
        format!("{}{}", self.ellipsis, tail(s, w - e))
    }

    /// Middle truncation for a branch, a model or a path, whose end tells it from the others. Any other name is
    /// cut at its end by [`Glyphs::trunc`].
    pub fn trunc_middle(&self, s: &str, w: usize) -> String {
        let s = collapse_ws(s);
        if s.width() <= w {
            return s;
        }
        let e = self.ellipsis.width();
        if w <= e {
            return head(&s, w);
        }
        let rest = w - e;
        let front = rest.div_ceil(2);
        format!("{}{}{}", head(&s, front), self.ellipsis, tail(&s, rest - front))
    }
}

/// Longest prefix whose display width fits `w`, measured on the whole prefix:
/// `⌨` is 1 and U+FE0F is 0, but the pair is 2. O(w²), fine for a title.
pub(crate) fn head(s: &str, w: usize) -> String {
    let mut end = 0;
    for (i, c) in s.char_indices() {
        let next = i + c.len_utf8();
        if s[..next].width() > w {
            break;
        }
        end = next;
    }
    s[..end].to_string()
}

/// Longest suffix whose display width fits `w`.
fn tail(s: &str, w: usize) -> String {
    let mut start = s.len();
    for (i, _) in s.char_indices().rev() {
        if s[i..].width() > w {
            break;
        }
        start = i;
    }
    s[start..].to_string()
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.trim().chars() {
        if c.is_whitespace() {
            gap = true;
        } else {
            if gap {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        }
    }
    out
}
