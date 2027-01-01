//! The status line (#1627), which scripts/agent-context hands its payload as `cockpit-tui hook
//! statusline`: the pane's context fill, its allowance (#1600), its session's title (#2091) and its branch's pull request (#3439) as pane
//! options, a reading that moved for the pane's account ([`super::plan::note`], #1603), and the line
//! Claude Code draws. An agent-view background worker's run writes nothing and carries the job marker
//! in its line (#2255), which `job-mark` prints alone for a wrapped status line.
use crate::data::pull::{self, PR, Place, Pull};
use crate::data::{Allowance, Answer, Lines, Payer, RL_FROM, RL_OWN, ROLE, WARN_AT, Window, clean_option_of, tmux_write, warn_line};
use crate::name::{TITLED, Whose, kept, same, whose};
use crate::poll::tick::job_mark;
use crate::settings::CONTEXT_FROM;
use crate::theme::{Glyphs, Theme, near};
use ratatui::style::Color;
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

/// The least columns a model's name that has no room whole is cut to. With less it is left out.
const NAME_W: usize = 24;

/// What a line has beside its numbers and the words of a warning.
#[derive(Clone, Copy)]
struct Way {
    /// The thinking level.
    level: bool,
    /// A bar's cells.
    bar: usize,
    /// How many of the numbers of what the session used.
    numbers: usize,
    /// The word "used".
    used: bool,
    /// The model's name, and whether it is cut to the room it has.
    model: Option<bool>,
}

const WHOLE: Way = Way {
    level: true,
    bar: 10,
    numbers: 2,
    used: true,
    model: Some(false),
};
const NO_LEVEL: Way = Way { level: false, ..WHOLE };
const SHORT_BARS: Way = Way { bar: 5, ..NO_LEVEL };
const ONE_NUMBER: Way = Way { numbers: 1, ..SHORT_BARS };
const NO_NUMBERS: Way = Way { numbers: 0, ..SHORT_BARS };
const NO_USED: Way = Way { used: false, ..NO_NUMBERS };
const NO_BARS: Way = Way { bar: 0, ..NO_USED };
const CUT_MODEL: Way = Way {
    model: Some(true),
    ..NO_BARS
};
const NO_MODEL: Way = Way { model: None, ..NO_BARS };
/// What goes, one thing after the other, until the line fits. The account goes last, and the line without it has what fits by the
/// same order. So a wider line never shows less of the account than a narrower one.
const WAYS: [Way; 9] = [
    WHOLE, NO_LEVEL, SHORT_BARS, ONE_NUMBER, NO_NUMBERS, NO_USED, NO_BARS, CUT_MODEL, NO_MODEL,
];

/// What the payload says, by the names of
/// <https://code.claude.com/docs/en/statusline>, "Available data".
#[derive(Debug, PartialEq)]
pub struct Seen {
    /// The context fill, whole, 0 to 100. None with no figure yet, as early in a session.
    pct: Option<u8>,
    /// `@panestate_rl`: `<minute>_<used 5h>_<reset 5h>_<used 7d>_<reset 7d>`, `-_-` for a window the
    /// payload lacks, and empty with neither. It starts with a digit, so tmux reads it as no flag.
    rl: String,
    /// `cost.total_api_duration_ms`, "Total time spent waiting for API responses in milliseconds", in
    /// digits, or `-` with none (#3254).
    api: String,
    /// When the payload was read, in unix seconds.
    now: u64,
    /// The session's name, on one line of up to 120 characters, empty with none.
    title: String,
    /// The session's id, by which [`TITLED`] says whose that name is (#3151).
    pub sid: String,
    /// The open pull request of the branch, and the folder the session is in now.
    pull: Option<Pull>,
    dir: String,
    model: String,
    /// The thinking level, empty for the usual one, "medium", and for a model without levels.
    effort: String,
    /// How many skills and MCP servers the session used ([`super::plugins::used::count`]).
    pub used: [usize; 2],
}

/// `v`'s field `key`. A null has null fields, and any other value that is no object is bad input.
fn at<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(o) => Some(o.get(key).unwrap_or(&Value::Null)),
        Value::Null => Some(v),
        _ => None,
    }
}

/// A field that is missing, null or false.
fn off(v: &Value) -> bool {
    matches!(v, Value::Null | Value::Bool(false))
}

/// The payload read at unix second `now`, or `None` for bad input, which writes and prints nothing.
pub fn read(payload: &[u8], now: u64) -> Option<Seen> {
    let v: Value = serde_json::from_slice(payload).ok()?;
    let name = match at(&v, "session_name")? {
        Value::String(s) => s.chars().filter(|c| *c >= ' ').take(120).collect(),
        _ => String::new(),
    };
    let model = match at(at(&v, "model")?, "display_name")? {
        Value::String(s) => s.clone(),
        m @ (Value::Number(_) | Value::Bool(true)) => m.to_string(),
        _ => String::new(),
    };
    Some(Seen {
        pct: fill(at(&v, "context_window")?)?,
        rl: allowance(at(&v, "rate_limits")?, now),
        api: at(&v, "cost")?["total_api_duration_ms"]
            .as_f64()
            .map_or("-".into(), |ms| (ms as u64).to_string()),
        now,
        used: [0; 2],
        sid: at(&v, "session_id")?.as_str().unwrap_or_default().into(),
        title: name,
        pull: Pull::read(&v["pr"]),
        dir: v["workspace"]["current_dir"].as_str().unwrap_or_default().into(),
        effort: v["effort"]["level"]
            .as_str()
            .filter(|l| *l != "medium" && l.bytes().all(|c| c.is_ascii_lowercase()))
            .unwrap_or_default()
            .into(),
        model: if model.is_empty() { "claude".into() } else { model },
    })
}

/// The fill of the `context_window` `w`: its `used_percentage`, else the input tokens' share of the
/// window, should a version drop it. Cache tokens can overshoot the window. The outer `None` is bad
/// input.
fn fill(w: &Value) -> Option<Option<u8>> {
    let used = at(w, "used_percentage")?;
    let used = if off(used) {
        let (size, now) = (at(w, "context_window_size")?, at(w, "current_usage")?);
        if off(size) || off(now) {
            return Some(None);
        }
        let mut sum = 0.0;
        for key in ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"] {
            let n = at(now, key)?;
            sum += if off(n) { 0.0 } else { n.as_f64()? };
        }
        let size = size.as_f64().filter(|s| *s != 0.0)?;
        sum / size * 100.0
    } else {
        used.as_f64()?
    };
    Some((used >= 0.0).then(|| used.min(100.0) as u8))
}

/// [`Seen::rl`] of the payload's `rate_limits`. Its `spend_limit` window is not read.
fn allowance(r: &Value, now: u64) -> String {
    let window = |key: &str| {
        let w = r.get(key)?;
        let (used, reset) = (w.get("used_percentage")?.as_f64()?, w.get("resets_at")?.as_f64()?);
        Some(format!("{}_{}", used.ceil().clamp(0.0, 100.0) as u8, reset.floor() as i64))
    };
    match (window("five_hour"), window("seven_day")) {
        (None, None) => String::new(),
        (a, b) => {
            let [a, b] = [a, b].map(|w| w.unwrap_or("-_-".into()));
            format!("{}_{a}_{b}", now / 60 * 60)
        }
    }
}

/// Whether the run is an agent-view background worker's, by lib/hook.sh's job_worker: it has
/// CLAUDE_JOB_DIR and no pane. It may touch no tmux (#174).
pub fn worker() -> bool {
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    set("CLAUDE_JOB_DIR") && !set("TMUX_PANE")
}

/// The columns the line may take, by `cols`, the COLUMNS Claude Code gives its width in. It cuts a line
/// that is less than 4 columns narrower (<https://code.claude.com/docs/en/statusline>, "Size output to
/// the terminal"). A Claude Code that gives none sets no limit.
pub fn room(cols: Option<&str>) -> usize {
    cols.and_then(|c| c.parse::<usize>().ok())
        .map_or(usize::MAX, |c| c.saturating_sub(4))
}

/// The local day and time of unix second `at`. No day where that is the day of `now`.
fn clock(at: u64, now: u64) -> Option<(Option<&'static str>, String)> {
    let local = |s: u64| {
        let s = libc::time_t::try_from(s).ok()?;
        // SAFETY: both pointers are to values of this frame, and tm is a plain struct of numbers
        // and a pointer nobody reads here.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            (!libc::localtime_r(&s, &mut tm).is_null()).then_some(tm)
        }
    };
    let (tm, today) = (local(at)?, local(now)?);
    let day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].get(usize::try_from(tm.tm_wday).ok()?)?;
    let other = (tm.tm_year, tm.tm_yday) != (today.tm_year, today.tm_yday);
    Some((other.then_some(*day), format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)))
}

/// What comes next for the window `w` that is low, read at `now`, or None for one that is not. The day alone
/// for a `week` that runs out: a point of its share moves the guess by hours.
fn next(w: Window, week: bool, now: u64) -> Option<String> {
    let said = |at| match clock(at, now)? {
        (Some(day), time) => Some(format!("{day} {time}")),
        (None, time) => Some(time),
    };
    let words = match w.runs_out().map(|s| now + s) {
        Some(at) if week => clock(at, now).map(|(day, _)| format!("runs out {}", day.unwrap_or("today"))),
        Some(at) => said(at).map(|t| format!("runs out {t}")),
        None if w.low() => said(now + w.left?).map(|t| format!("resets {t}")),
        None => return None,
    };
    Some(words.unwrap_or_default())
}

/// How the line looks, as the options of the pane's server say.
pub struct Look {
    th: Theme,
    lines: Lines,
    /// Whose name the line shows, and its limits only when they are surely the login's.
    pub(super) payer: Payer,
    /// The pane's [`RL_FROM`] as it was read.
    from: String,
    /// Whether a click on a link of the line works, so it has some: cockpit has the click, and tmux the mouse.
    links: bool,
}

impl Look {
    /// The roles the line draws in.
    const ROLES: [&str; 4] = ["@thm_running", "@thm_faint", "@thm_error", "@thm_needs"];

    /// The options [`Look::from_said`] reads first, in its order, before [`Payer::OPTIONS`].
    const OPTIONS: [&str; 5] = ["@cockpit_icons", "@cockpit_warn_5h", "@cockpit_warn_7d", "@cockpit_links", "mouse"];

    /// The tmux format of what [`Look::from_said`] reads.
    fn ask() -> String {
        let of = Self::OPTIONS.iter().chain(&Payer::OPTIONS);
        let of: String = of.map(|o| clean_option_of(o) + "\u{1f}").collect();
        format!("{of}{}", Theme::ask(&Self::ROLES))
    }

    /// The look for the claude that `seen` is of, and the rest of `said` after its fields. `whole` is
    /// whether tmux printed all of `said`.
    fn from_said<'a>(said: &'a str, seen: &Seen, whole: bool) -> Option<(Self, &'a str)> {
        let [
            icons,
            five,
            week,
            links,
            mouse,
            claude,
            session,
            cfg,
            unseen,
            bill,
            pool,
            from,
            theme,
            rest,
        ] = said.splitn(14, US).collect::<Vec<_>>()[..]
        else {
            return None;
        };
        let look = Look {
            th: Theme {
                g: Glyphs::of(icons.trim()),
                ..Theme::from_said(theme)
            },
            // the board logs a value it refuses
            lines: Lines {
                five: warn_line(five, WARN_AT.0).ok(),
                week: warn_line(week, WARN_AT.1).ok(),
            },
            payer: Payer::of(
                &seen.sid,
                &seen.shown(),
                whole.then_some([claude, session, cfg, unseen, bill, pool, from]),
            ),
            from: from.into(),
            links: links == "on" && matches!(mouse, "1" | "on"),
        };
        Some((look, rest))
    }

    /// With no answer from tmux: the shipped lines, and no colour, since nobody says whether the
    /// terminal is light. A pane has [`Payer::Unknown`] then. A worker has no pane, and so no bill.
    pub fn shipped(payer: Payer) -> Self {
        Look {
            th: Theme {
                g: Glyphs::from_env(),
                ..Theme::no_color()
            },
            lines: Lines {
                five: Some(WARN_AT.0),
                week: Some(WARN_AT.1),
            },
            payer,
            from: String::new(),
            links: false,
        }
    }
}

/// The address of a link in the line, by which `cockpit.tmux` knows what a click on it opens: the list of
/// the skills and servers, or the accounts.
const USED: &str = "cockpit:used";
const ACCOUNTS: &str = "cockpit:accounts";

/// One part of the line, in its place.
struct Part {
    /// The order in which parts come into a line that has no room for all.
    rank: u8,
    /// Whether it belongs to the part before it, with a space between them and no dot.
    joined: bool,
    /// Its text and each text's colour. Claude Code draws text without one grey.
    text: Vec<(String, Color)>,
    /// The address a click on it opens, and the words that are underlined to say so.
    link: Option<(&'static str, String)>,
}

impl Part {
    /// The columns between this part and the one before it.
    fn gap(&self) -> usize {
        if self.joined { 1 } else { 3 }
    }

    fn width(&self) -> usize {
        self.text.iter().map(|(s, _)| s.width()).sum()
    }
}

/// The columns of `parts` in one line.
fn width(parts: &[Part]) -> usize {
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| p.width() + if i > 0 { p.gap() } else { 0 })
        .sum()
}

/// The job marker of the payload's session, or none for a session id the poller would not read back.
pub fn mark(payload: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(payload).ok()?;
    job_mark(v.get("session_id")?.as_str()?)
}

/// A part after the limits, which no narrow line takes out by its rank.
fn grey(joined: bool, text: String) -> Part {
    Part {
        rank: u8::MAX,
        joined,
        text: vec![(text, Color::Reset)],
        link: None,
    }
}

impl Seen {
    /// The parts of the line by `way`, each in its place, but for the model: how much of the
    /// context and of each limit is used, one that is low with a mark and in a colour, and what comes next
    /// for it. The word "used" stands once, on the part that stays at any width.
    fn parts(&self, way: Way, look: &Look) -> Vec<Part> {
        let n = way.bar;
        let (th, g) = (&look.th, &look.th.g);
        let mut parts = vec![];
        let mut put = |rank: [u8; 3], name: &str, used: u8, next: Option<String>| {
            let link = |words: &str| (name != "context").then(|| (ACCOUNTS, words.to_string()));
            let low = next.is_some();
            let c = th.limit(used, low);
            let ((full, free), gap) = (g.bar(used, n), if n > 0 { " " } else { "" });
            let (mark, words) = if low {
                (format!("{} ", g.warn), c)
            } else {
                (String::new(), Color::Reset)
            };
            parts.push(Part {
                rank: rank[usize::from(!low)],
                joined: false,
                text: vec![
                    (format!("{mark}{name} "), words),
                    (full, c),
                    (free, th.faint),
                    (format!("{gap}{used}%"), words),
                ],
                link: link(name),
            });
            if let Some(next) = next.filter(|n| !n.is_empty()) {
                parts.push(Part {
                    rank: rank[2],
                    joined: true,
                    text: vec![(next, c)],
                    link: link(""),
                });
            }
        };
        if let Some(pct) = self.pct {
            let low = u32::from(pct) >= CONTEXT_FROM;
            put([0, 0, 7], "context", pct, low.then(|| "/compact soon".into()));
        }
        let open = Allowance::parse(&self.rl, self.now, look.lines).filter(|_| look.payer.limits());
        let [five, week] = open.map_or([None; 2], |a| [a.five, a.week]);
        for (rank, name, w) in [([1, 3, 5], "5h", five), ([2, 4, 6], "7d", week)] {
            let Some(w) = w else { continue };
            put(rank, name, w.used, next(w, name == "7d", self.now));
        }
        if way.used
            && let Some((s, _)) = parts.iter_mut().min_by_key(|p| p.rank).and_then(|p| p.text.last_mut())
        {
            s.push_str(" used");
        }
        parts
    }

    /// The parts the line has by `way`: [`Seen::parts`], then the model, its thinking level, `account` and the numbers, where a 0
    /// is none. None where they don't fit in `w` columns. A model with nothing before it stays, cut in the middle, while any
    /// of it fits.
    fn fitted(&self, way: Way, account: Option<&str>, w: usize, look: &Look) -> Option<Vec<Part>> {
        let mut parts = self.parts(way, look);
        let after = account.map_or(0, |a| 3 + a.width());
        let alone = parts.is_empty();
        let left = w.saturating_sub(after + if alone { 0 } else { width(&parts) + 3 });
        let room = match way.model {
            Some(false) => usize::MAX,
            Some(true) if left >= NAME_W => left,
            _ if alone => left,
            _ => 0,
        };
        let model = look.th.g.trunc_middle(&self.model, room);
        if !model.is_empty() {
            parts.push(grey(false, model));
        }
        if way.level && !self.effort.is_empty() {
            parts.push(grey(true, self.effort.clone()));
        }
        parts.extend(account.map(|a| grey(false, a.into())));
        let numbers = ["skills", "mcp"].into_iter().zip(self.used).filter(|(_, n)| *n > 0);
        parts.extend(numbers.take(way.numbers).map(|(what, n)| {
            let text = format!("{what} {n}");
            Part {
                link: Some((USED, text.clone())),
                ..grey(false, text)
            }
        }));
        (width(&parts) <= w).then_some(parts)
    }

    /// The line in `w` columns: the first of [`WAYS`] that fits, with the account or else without it. Where not even the last one fits,
    /// the parts of the highest rank go until the rest does, and the one of the lowest stays at any width, the context when there is one. A worker's marker `mark` stands for the first dot, and leads a line that has none.
    pub fn line(&self, w: usize, look: &Look, mark: Option<&str>) -> String {
        // the marker may lead, with its space
        let w = w.saturating_sub(if mark.is_some() { 2 } else { 0 });
        let account = look.payer.name().map(crate::data::accounts::shown);
        let fits = [account.as_deref(), None]
            .into_iter()
            .find_map(|a| WAYS.iter().find_map(|way| self.fitted(*way, a, w, look)));
        let mut parts = fits.unwrap_or_else(|| self.parts(NO_MODEL, look));
        while parts.len() > 1 && width(&parts) > w {
            let last = parts.iter().map(|p| p.rank).max();
            parts.retain(|p| Some(p.rank) != last);
        }
        let (mut line, mut mark) = (String::new(), mark);
        for (i, p) in parts.iter().enumerate() {
            match i {
                0 => {}
                _ if p.joined => line += " ",
                _ => line += &format!(" {} ", mark.take().unwrap_or(look.th.g.dot)),
            }
            let (to, words) = p.link.as_ref().filter(|_| look.links).map_or(("", ""), |(to, w)| (*to, w));
            if !to.is_empty() {
                line += &format!("\x1b]8;;{to}\x1b\\");
            }
            for (text, c) in &p.text {
                // the words are in the first text that has them
                let text = &match words {
                    "" => text.clone(),
                    w => text.replacen(w, &format!("\x1b[4m{w}\x1b[24m"), 1),
                };
                match near(*c) {
                    Some(n) if !text.is_empty() => line += &format!("\x1b[38;5;{n}m{text}\x1b[39m"),
                    _ => line += text,
                }
            }
            if !to.is_empty() {
                line += "\x1b]8;;\x1b\\";
            }
        }
        let line = match mark {
            Some(m) => [m, &line].join(" ").trim_end().into(),
            None => line,
        };
        if line.is_empty() { line } else { line + "\n" }
    }

    /// What this line shows, as [`RL_FROM`] keeps it with no [`RL_OWN`], or `-` when it cannot tell a new answer.
    fn shown(&self) -> String {
        if self.api == "-" || !crate::board::is_session_id(&self.sid) {
            return "-".into();
        }
        let limits = self.rl.split_once('_').map_or("-_-_-_-", |(_, l)| l);
        format!("{}_{}_{limits}", self.sid, self.api)
    }

    /// Writes what moved on `pane` but for the limits. How the line looks, and the allowance when the account's file is to
    /// have it: that of a new answer, once the payload has a context figure. A line that is drawn again
    /// with no new answer has an old one, and says nothing on how much is used now.
    ///
    /// The title goes in a call of its own, set or unset, only after a whole read
    /// that differs: the last field is a 1 only a whole read prints (#707). The payer is known only then too.
    pub fn write(&self, pane: &str) -> (Look, Option<&str>) {
        let said = tmux_write(&self.call(pane).iter().map(String::as_str).collect::<Vec<_>>()).unwrap_or_default();
        if crate::data::replaced() {
            return (Look::shipped(Payer::Unknown), None); // the pane's account is the new claude's (#3070)
        }
        let (said, whole) = said.trim_end_matches('\n').rsplit_once(US).unwrap_or_default();
        let whole = whole == "1";
        let (look, held) = Look::from_said(said, self, whole).unwrap_or_else(|| (Look::shipped(Payer::Unknown), ""));
        // a title set by hand may hold any byte
        let (titled, held) = held.split_once(US).unwrap_or_default();
        let (pr, held) = held.split_once(US).unwrap_or_default();
        match pull::heard(pr, self.pull.clone(), || Place::at(&self.dir), self.now).filter(|_| whole) {
            Some(Some(v)) => tmux_write(&["set-option", "-p", "-t", pane, PR, &v]),
            Some(None) => tmux_write(&["set-option", "-pu", "-t", pane, PR]),
            None => None,
        };
        let (role, title) = held.split_once(US).unwrap_or_default();
        // #3151: the pane's own name, given back, is no title: a pane with no description would show it twice
        let ours = whose(&self.title, kept(titled, &self.sid)) == Whose::Cockpits;
        let new = if ours || same(&self.title) == same(role) { "" } else { &self.title };
        if whole && title != new {
            let name = crate::branch::semi_esc(new.to_string());
            match name.is_empty() {
                true => tmux_write(&["set-option", "-pu", "-t", pane, "@cockpit_title"]),
                false => tmux_write(&["set-option", "-p", "-t", pane, "@cockpit_title", &name]),
            };
        }
        let new = look.payer.new_limits() && self.pct.is_some() && !self.rl.is_empty();
        (look, new.then_some(self.rl.as_str()))
    }

    /// The limits on `pane`, after the account's file: the option of a new answer, and the mark [`RL_FROM`], which moves to
    /// that answer only once it is `filed`. So a run that is cut off before leaves it to the next line. A switch may have
    /// come since `look` was read, so the write asks for the same mark and no bill.
    pub fn mark(&self, pane: &str, look: &Look, filed: bool) {
        let Payer::Login { answer, .. } = &look.payer else { return };
        let mut set = String::new();
        let mut put = |option: &str, v: &str| {
            let one = format!("set-option -pq -t {pane} {option} {v} ; ");
            set += &one.repeat(2); // tmux can cut one name (#747)
        };
        let new = *answer == Answer::New;
        if new && self.pct.is_some() && !self.rl.is_empty() {
            put("@panestate_rl", &self.rl);
        }
        let own = if *answer == Answer::None { "" } else { RL_OWN };
        let mark = format!("{own}{}", self.shown());
        if mark != look.from && (!new || filed || self.rl.is_empty()) {
            put(RL_FROM, &mark);
        }
        if set.is_empty() {
            return;
        }
        // a mark of other characters is none of cockpit's, and would end the format
        let plain = look.from.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        let same = if plain {
            format!("#{{==:#{{{RL_FROM}}},{}}}", look.from)
        } else {
            "1".into()
        };
        let test = format!("#{{?#{{&&:#{{==:#{{@cockpit_bill}},}},{same}}},1,0}}");
        tmux_write(&["if-shell", "-F", "-t", pane, &test, set.trim_end_matches(" ; ")]);
    }

    /// The one tmux call of a run that shows nothing new. An unchanged set-option still redraws, so each value is compared
    /// first, by a test that reads 1 only for an equal compare read whole (#713). tmux expands a set's option name as a format
    /// too, and a cut name fails that set and drops the rest of its list (#747): so every set carries -q
    /// and is tested again after it. The session's gauge cells, which the bar's tab budget takes off,
    /// are summed here, so no redraw walks the windows.
    fn call(&self, pane: &str) -> Vec<String> {
        let read = format!(
            "{}{US}#{{s/{US}/ /:#{{{TITLED}}}}}{US}#{{s/{US}/ /:#{{{PR}}}}}{US}#{{s/{US}/ /:#{{{ROLE}}}}}{US}#{{@cockpit_title}}{US}#{{?#{{pane_id}},1,0}}",
            Look::ask()
        );
        let mut c = ["display-message", "-p", "-t", pane, &read].map(String::from).to_vec();
        let mut put = |test: &str, set: &str, then: &str| {
            let set = format!("{set} ; if -F -t {pane} '{test}' {{}} {{ {set} }}{then}");
            c.extend([";", "if-shell", "-F", "-t", pane, test, "", &set].map(String::from));
        };
        if let Some(pct) = self.pct {
            let cells = crate::panestate::CELLS;
            let sum = format!("#{{?#{{e|==:{cells},#{{@cockpit_ctx_all}}}},1,0}}");
            let set = format!("set-option -qF -t {pane} @cockpit_ctx_all '{cells}'");
            put(
                &format!("#{{?#{{==:#{{@panestate_ctx}},{pct}}},1,0}}"),
                &format!("set-option -pq -t {pane} @panestate_ctx {pct}"),
                &format!(" ; if -F -t {pane} '{sum}' {{}} {{ {set} ; if -F -t {pane} '{sum}' {{}} {{ {set} }} }}"),
            );
            if self.rl.is_empty() {
                let none = "#{?#{==:#{@panestate_rl},},1,0}";
                put(none, &format!("set-option -pqu -t {pane} @panestate_rl"), "");
            }
        }
        c
    }
}

const US: char = '\u{1f}';

#[cfg(test)]
mod tests {
    use super::*;

    /// One account, whose limits the payload has.
    const OURS: Payer = Payer::Login {
        name: None,
        answer: Answer::Seen,
    };

    #[test]
    fn the_toolbar_keeps_the_context_at_any_width() {
        let line = |model: &str, says: &str, cols: &str, mark| {
            let p = format!(r#"{{"model":{{"display_name":"{model}"}},{says}}}"#);
            read(p.as_bytes(), 0).unwrap().line(room(Some(cols)), &Look::shipped(OURS), mark)
        };
        let used = |ctx: u8, five: u8| {
            format!(
                r#""context_window":{{"used_percentage":{ctx}}},"rate_limits":{{
                "five_hour":{{"used_percentage":{five},"resets_at":60}},"seven_day":{{"used_percentage":18,"resets_at":60}}}}"#
            )
        };
        let half = used(52, 42);
        let name = "eu.anthropic.claude-fable-5-2-20261104-v1:0 (1M context)";
        let short = "context ━━╸── 52% used · 5h ━━─── 42% · 7d ╸──── 18%";
        let bare = "context 52% · 5h 42% · 7d 18%";
        let whole = "context ━━━━━───── 52% used · 5h ━━━━────── 42% · 7d ━╸──────── 18% · Fable 5.2\n";
        assert_eq!(line("Fable 5.2", &half, "106", None), whole);
        assert_eq!(line("Fable 5.2", &half, "106", Some("M")), whole.replacen('·', "M", 1));
        assert_eq!(line(name, &half, "115", None), format!("{short} · {name}\n"));
        assert_eq!(
            line(name, &half, "86", None),
            format!("{bare} · eu.anthropic.claude-fable…261104-v1:0 (1M context)\n")
        );
        assert_eq!(line("Fable 5.2", &half, "56", None), format!("{bare} · Fable 5.2\n"));
        // a phone has the numbers alone
        assert_eq!(line("Fable 5.2", &half, "44", None), format!("{bare}\n"));
        assert_eq!(line("Fable 5.2", &half, "22", Some("M")), "M context 52%\n");
        assert_eq!(line("Fable 5.2", &used(1, 100), "44", None), "context 1% · ⚠ 5h 100% · 7d 18%\n");
        assert_eq!(line("Fable 5.2", &used(99, 0), "44", None), "⚠ context 99% · 5h 0% · 7d 18%\n");
        // a limit that is used up stays beside a full context
        assert_eq!(line("Fable 5.2", &used(99, 100), "37", None), "⚠ context 99% · ⚠ 5h 100%\n");
        assert_eq!(line("Fable 5.2", r#""rate_limits":null"#, "44", None), "Fable 5.2\n");
        assert_eq!(line(name, r#""rate_limits":null"#, "20", None), "eu.anthr…ontext)\n");
        assert_eq!(line("Fable\\n 5.2", r#""rate_limits":null"#, "44", None), "Fable 5.2\n");
        // a worker's marker takes two columns of the room
        assert_eq!(line("Fable 5.2", r#""rate_limits":null"#, "14", Some("M")), "M Fabl…5.2\n");
        // a plan can have one limit alone
        let (week, five) = (half.replace("five_hour", "gone"), half.replace("seven_day", "gone"));
        assert_eq!(
            line("Fable 5.2", &week, "106", None),
            "context ━━━━━───── 52% used · 7d ━╸──────── 18% · Fable 5.2\n"
        );
        assert_eq!(
            line("Fable 5.2", &five, "106", None),
            "context ━━━━━───── 52% used · 5h ━━━━────── 42% · Fable 5.2\n"
        );
        // the week at 98% is under its line of 3% left
        // with the day where the time zone puts one between
        let at = |s: u64| match clock(s, 0).unwrap() {
            (Some(day), time) => format!("{day} {time}"),
            (None, time) => time,
        };
        let low = format!("context ━━━━━───── 52% used · ⚠ 7d ━━━━━━━━━╸ 98% resets {}", at(60));
        assert_eq!(line("Fable 5.2", &week.replace(":18", ":98"), "106", None), low + " · Fable 5.2\n");
        let full = line("Fable 5.2", r#""context_window":{"used_percentage":80}"#, "106", None);
        assert_eq!(full, "⚠ context ━━━━━━━━── 80% used /compact soon · Fable 5.2\n");
        // two hours into the 5 and two days into the week, 15 points too fast and a little less
        let pace = |five: u8, week: u8| {
            let says = used(52, five).replace(":18", &format!(":{week}"));
            let says = says.replacen(":60", ":10800", 1).replacen(":60}", ":432000}", 1);
            line("Fable 5.2", &(says + r#","effort":{"level":"high"}"#), "209", None)
        };
        let (out, day) = (at(7200 * 45 / 55), clock(172800 * 55 / 45, 0).unwrap().0.unwrap());
        let fast = format!("⚠ 5h ━━━━━╸──── 55% runs out {out} · ⚠ 7d ━━━━╸───── 45% runs out {day}");
        assert_eq!(pace(55, 45), format!("context ━━━━━───── 52% used · {fast} · Fable 5.2 high\n"));
        let calm = "context ━━━━━───── 52% used · 5h ━━━━━───── 54% · 7d ━━━━────── 43% · Fable 5.2 high\n";
        assert_eq!(pace(54, 43), calm);
        // the level goes before the bar gets short
        let says = r#""context_window":{"used_percentage":52},"effort":{"level":"xhigh"}"#;
        assert_eq!(line("Fable 5.2", says, "48", None), "context ━━━━━───── 52% used · Fable 5.2\n");
        assert_eq!(
            line("Fable 5.2", says, "49", None),
            "context ━━━━━───── 52% used · Fable 5.2 xhigh\n"
        );
        // the account, and no limit where nobody knows whose it is
        let on = |cols: &str, payer: Payer| {
            let p = format!(r#"{{"model":{{"display_name":"Fable 5.2"}},{week},"effort":{{"level":"high"}}}}"#);
            read(p.as_bytes(), 0).unwrap().line(room(Some(cols)), &Look::shipped(payer), None)
        };
        let end = "Fable 5.2 high · account work-billing\n";
        let login = |answer| Payer::Login {
            name: Some("work-billing".into()),
            answer,
        };
        assert_eq!(
            on("106", login(Answer::Seen)),
            format!("context ━━━━━───── 52% used · 7d ━╸──────── 18% · {end}")
        );
        assert_eq!(on("106", login(Answer::None)), format!("context ━━━━━───── 52% used · {end}"));
        assert_eq!(
            on("106", Payer::Billed("work-billing".into())),
            format!("context ━━━━━───── 52% used · {end}")
        );
        assert_eq!(on("106", Payer::Unknown), "context ━━━━━───── 52% used · Fable 5.2 high\n");
        // one thing after the other goes for the account, which stays whole and shows at every larger width
        let seen = |cols: &str| on(cols, login(Answer::Seen));
        let named = "Fable 5.2 · account work-billing\n";
        assert_eq!(seen("86"), format!("context ━━━━━───── 52% used · 7d ━╸──────── 18% · {named}"));
        assert_eq!(seen("85"), format!("context ━━╸── 52% used · 7d ╸──── 18% · {named}"));
        assert_eq!(seen("75"), format!("context ━━╸── 52% · 7d ╸──── 18% · {named}"));
        assert_eq!(seen("70"), format!("context 52% · 7d 18% · {named}"));
        assert_eq!(seen("58"), "context 52% · 7d 18% · account work-billing\n");
        // with no room for it, the rest comes back
        assert_eq!(seen("46"), "context 52% · 7d 18% · Fable 5.2\n");
        let mut shown = false;
        for w in 44..=120 {
            let line = seen(&w.to_string());
            let has = line.ends_with("· account work-billing\n");
            assert!(
                line.trim_end().width() <= w - 4 && !line.contains('…') && has >= shown,
                "{w}: {line}"
            );
            shown = has;
        }
        // a new session has the model and the account alone, and no dot before the one that is left
        let new = read(br#"{"model":{"display_name":"Fable 5.2"}}"#, 0).unwrap();
        let new = |w| new.line(w, &Look::shipped(login(Answer::Seen)), None);
        assert_eq!(new(32), "Fable 5.2 · account work-billing\n");
        assert_eq!(new(20), "account work-billing\n");
        assert_eq!(new(19), "Fable 5.2\n");
        // the numbers go first, the servers' before the skills', and none is a 0
        let on = |cols: &str, used| {
            let p = format!(r#"{{"model":{{"display_name":"Fable 5.2"}},{week}}}"#);
            let seen = Seen {
                used,
                ..read(p.as_bytes(), 0).unwrap()
            };
            seen.line(room(Some(cols)), &Look::shipped(OURS), None)
        };
        let short = "context ━━╸── 52% used · 7d ╸──── 18% · Fable 5.2";
        assert_eq!(on("73", [3, 2]), format!("{short} · skills 3 · mcp 2\n"));
        assert_eq!(on("65", [3, 2]), format!("{short} · skills 3\n"));
        assert_eq!(on("55", [3, 2]), format!("{short}\n"));
        assert_eq!(on("61", [0, 2]), format!("{short} · mcp 2\n"));
        // each limit and number is a link where a click on it works
        let p = format!(r#"{{"model":{{"display_name":"Fable 5.2"}},{week}}}"#);
        let seen = Seen {
            used: [3, 0],
            ..read(p.as_bytes(), 0).unwrap()
        };
        let mut look = Look::shipped(OURS);
        let plain = seen.line(99, &look, None);
        look.links = true;
        let linked = plain
            .replace(
                "7d ━╸──────── 18%",
                "\x1b]8;;cockpit:accounts\x1b\\\x1b[4m7d\x1b[24m ━╸──────── 18%\x1b]8;;\x1b\\",
            )
            .replace("skills 3", "\x1b]8;;cockpit:used\x1b\\\x1b[4mskills 3\x1b[24m\x1b]8;;\x1b\\");
        assert_eq!(seen.line(99, &look, None), linked);
        // the dot of the icons, and a worker's marker in its place
        let mut ascii = Look::shipped(OURS);
        ascii.th.g = Glyphs::of("ascii");
        let seen = read(br#"{"context_window":{"used_percentage":0},"effort":{"level":"high"}}"#, 0).unwrap();
        assert!(seen.line(99, &ascii, None).ends_with(" . claude high\n"));
        assert!(seen.line(99, &ascii, Some("M")).ends_with(" M claude high\n"));
        // the red of a used up limit is the nearest of the 256, not Claude Code's pink
        assert_eq!(near(Theme::fixed().needs), Some(203));
    }
}
