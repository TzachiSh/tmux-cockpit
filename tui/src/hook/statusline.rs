//! The status line (#1627), which scripts/agent-context hands its payload as `cockpit-tui hook
//! statusline`: the pane's context fill, its allowance (#1600) and its session's title (#2091) as pane
//! options, a reading that moved for the pane's account ([`super::plan::note`], #1603), and the line
//! Claude Code draws. An agent-view background worker's run writes nothing and carries the job marker
//! in its line (#2255), which `job-mark` prints alone for a wrapped status line.
use crate::data::{Allowance, Lines, ROLE, tmux_write};
use crate::name::{TITLED, Whose, kept, same, whose};
use crate::poll::tick::job_mark;
use crate::theme::Glyphs;
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

/// The least columns a model's name that has no room whole is cut to. With less it is left out.
const NAME_W: usize = 24;
/// A bar's cells, and those of one in a line that has no room for all its parts.
const BAR: [usize; 2] = [10, 6];

/// What the payload says, by the names of
/// <https://code.claude.com/docs/en/statusline>, "Available data".
#[derive(Debug, PartialEq)]
pub struct Seen {
    /// The context fill, whole, 0 to 100. None with no figure yet, as early in a session.
    pct: Option<u8>,
    /// `@panestate_rl`: `<minute>_<used 5h>_<reset 5h>_<used 7d>_<reset 7d>`, `-_-` for a window the
    /// payload lacks, and empty with neither. It starts with a digit, so tmux reads it as no flag.
    rl: String,
    /// The used share of the 5-hour and the weekly window in `rl`, for one still open.
    used: [Option<u8>; 2],
    /// The session's name, on one line of up to 120 characters, empty with none.
    title: String,
    /// The session's id, by which [`TITLED`] says whose that name is (#3151).
    sid: String,
    model: String,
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
    let pct = fill(at(&v, "context_window")?)?;
    let rl = allowance(at(&v, "rate_limits")?, now);
    let open = Allowance::parse(&rl, now, Lines::NONE);
    Some(Seen {
        pct,
        used: open.map_or([None; 2], |a| [a.five, a.week].map(|w| w.map(|w| w.used))),
        rl,
        sid: at(&v, "session_id")?.as_str().unwrap_or_default().into(),
        title: name,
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

/// A bar of `n` cells for `used` percent. It is empty at 0 alone and full at 100 alone.
fn bar(used: u8, n: usize, g: &Glyphs) -> String {
    let used = usize::from(used);
    let on = match used {
        0 | 100.. => used.min(100) * n / 100,
        _ => ((used * n + 50) / 100).clamp(1, n - 1),
    };
    let off = if g.ascii { g.bar_track } else { "░" };
    g.eighths[8].repeat(on) + &off.repeat(n - on)
}

/// The job marker of the payload's session, or none for a session id the poller would not read back.
pub fn mark(payload: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(payload).ok()?;
    job_mark(v.get("session_id")?.as_str()?)
}

impl Seen {
    /// The line in `w` columns: a bar for the context and for each limit, as far as used, then the
    /// model. Where not all fits, the bars are short, then the model's name is cut in the middle, with
    /// [`NAME_W`] columns or more, and after that the parts go from the end. The first stays. A worker's
    /// marker `mark` is the first `·`, and leads a line that has none.
    pub fn line(&self, w: usize, mark: Option<&str>) -> String {
        let g = Glyphs::from_env();
        let bars = |n: usize| -> Vec<String> {
            [("context", self.pct), ("5h", self.used[0]), ("7d", self.used[1])]
                .into_iter()
                .filter_map(|(name, used)| Some(format!("{name} {}", bar(used?, n, &g))))
                .collect()
        };
        let free = |p: &[String]| w.saturating_sub(p.iter().map(|s| s.width() + 3).sum());
        let mut parts = bars(BAR[0]);
        if self.model.width() > free(&parts) {
            parts = bars(BAR[1]);
        }
        let left = free(&parts);
        if self.model.width() <= left || left >= NAME_W {
            parts.push(g.trunc_middle(&self.model, left));
        }
        while parts.len() > 1 && parts.join(" · ").width() > w {
            parts.pop();
        }
        let line = parts.join(" · ");
        let line = match mark {
            Some(m) if parts.len() > 1 => line.replacen('·', m, 1),
            Some(m) => [m, &line].join(" ").trim_end().into(),
            None => line,
        };
        if line.is_empty() { line } else { line + "\n" }
    }

    /// Writes what moved on `pane`. The allowance, when the account's file is to have it too: one that
    /// moved, once the payload has a context figure.
    ///
    /// The first call prints what the pane holds before it writes, so a reading that moved is known
    /// with no second call. The title goes in a call of its own, set or unset, only after a whole read
    /// that differs: the last field is a 1 only a whole read prints (#707).
    pub fn write(&self, pane: &str) -> Option<&str> {
        let said = tmux_write(&self.call(pane).iter().map(String::as_str).collect::<Vec<_>>()).unwrap_or_default();
        if crate::data::replaced() {
            return None; // the pane's account is the new claude's (#3070)
        }
        let (held, whole) = said.trim_end_matches('\n').rsplit_once(US).unwrap_or_default();
        // a title set by hand may hold any byte
        let (rl, held) = held.split_once(US).unwrap_or((held, ""));
        let (titled, held) = held.split_once(US).unwrap_or_default();
        let (role, title) = held.split_once(US).unwrap_or_default();
        // #3151: the pane's own name, given back, is no title: a pane with no description would show it twice
        let ours = whose(&self.title, kept(titled, &self.sid)) == Whose::Cockpits;
        let new = if ours || same(&self.title) == same(role) { "" } else { &self.title };
        if whole == "1" && title != new {
            let name = crate::branch::semi_esc(new.to_string());
            match name.is_empty() {
                true => tmux_write(&["set-option", "-pu", "-t", pane, "@cockpit_title"]),
                false => tmux_write(&["set-option", "-p", "-t", pane, "@cockpit_title", &name]),
            };
        }
        (self.pct.is_some() && !self.rl.is_empty() && rl != self.rl).then_some(self.rl.as_str())
    }

    /// The one tmux call of a run. An unchanged set-option still redraws, so each value is compared
    /// first, by a test that reads 1 only for an equal compare read whole (#713), and the allowance has
    /// its own, so a minute's new stamp rewrites only it. tmux expands a set's option name as a format
    /// too, and a cut name fails that set and drops the rest of its list (#747): so every set carries -q
    /// and is tested again after it. The session's gauge cells, which the bar's tab budget takes off,
    /// are summed here, so no redraw walks the windows.
    fn call(&self, pane: &str) -> Vec<String> {
        let read = format!(
            "#{{@panestate_rl}}{US}#{{s/{US}/ /:#{{{TITLED}}}}}{US}#{{s/{US}/ /:#{{{ROLE}}}}}{US}#{{@cockpit_title}}{US}#{{?#{{pane_id}},1,0}}"
        );
        let mut c = ["display-message", "-p", "-t", pane, &read].map(String::from).to_vec();
        let Some(pct) = self.pct else { return c };
        let mut put = |test: &str, set: &str, then: &str| {
            let body = format!("{set} ; if -F -t {pane} '{test}' {{}} {{ {set} }}{then}");
            c.extend([";", "if-shell", "-F", "-t", pane, test, "", &body].map(String::from));
        };
        let cells = crate::panestate::CELLS;
        let sum = format!("#{{?#{{e|==:{cells},#{{@cockpit_ctx_all}}}},1,0}}");
        let set = format!("set-option -qF -t {pane} @cockpit_ctx_all '{cells}'");
        put(
            &format!("#{{?#{{==:#{{@panestate_ctx}},{pct}}},1,0}}"),
            &format!("set-option -pq -t {pane} @panestate_ctx {pct}"),
            &format!(" ; if -F -t {pane} '{sum}' {{}} {{ {set} ; if -F -t {pane} '{sum}' {{}} {{ {set} }} }}"),
        );
        let rl = &self.rl;
        let set = match rl.is_empty() {
            true => format!("set-option -pqu -t {pane} @panestate_rl"),
            false => format!("set-option -pq -t {pane} @panestate_rl {rl}"),
        };
        put(&format!("#{{?#{{==:#{{@panestate_rl}},{rl}}},1,0}}"), &set, "");
        c
    }
}

const US: char = '\u{1f}';

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toolbar_keeps_the_context_at_any_width() {
        let line = |model: &str, says: &str, cols: &str, mark| {
            let p = format!(r#"{{"model":{{"display_name":"{model}"}},{says}}}"#);
            read(p.as_bytes(), 0).unwrap().line(room(Some(cols)), mark)
        };
        let used = |ctx: u8, five: u8| {
            format!(
                r#""context_window":{{"used_percentage":{ctx}}},"rate_limits":{{
                "five_hour":{{"used_percentage":{five},"resets_at":60}},"seven_day":{{"used_percentage":18,"resets_at":60}}}}"#
            )
        };
        let half = used(52, 42);
        let name = "eu.anthropic.claude-fable-5-2-20261104-v1:0 (1M context)";
        let short = "context ███░░░ · 5h ███░░░ · 7d █░░░░░";
        let whole = "context █████░░░░░ · 5h ████░░░░░░ · 7d ██░░░░░░░░ · Fable 5.2\n";
        assert_eq!(line("Fable 5.2", &half, "106", None), whole);
        assert_eq!(line("Fable 5.2", &half, "106", Some("M")), whole.replacen('·', "M", 1));
        assert_eq!(line(name, &half, "106", None), format!("{short} · {name}\n"));
        assert_eq!(line(name, &half, "72", None), format!("{short} · eu.anthropic.… (1M context)\n"));
        assert_eq!(line("Fable 5.2", &half, "44", None), format!("{short}\n"));
        assert_eq!(line("Fable 5.2", &half, "20", Some("M")), "M context ███░░░\n");
        assert_eq!(
            line("Fable 5.2", &used(1, 100), "44", None),
            "context █░░░░░ · 5h ██████ · 7d █░░░░░\n"
        );
        assert_eq!(
            line("Fable 5.2", &used(99, 0), "44", None),
            "context █████░ · 5h ░░░░░░ · 7d █░░░░░\n"
        );
        assert_eq!(line("Fable 5.2", r#""rate_limits":null"#, "44", None), "Fable 5.2\n");
        // a plan can have one limit alone
        let (week, five) = (half.replace("five_hour", "gone"), half.replace("seven_day", "gone"));
        assert_eq!(
            line("Fable 5.2", &week, "106", None),
            "context █████░░░░░ · 7d ██░░░░░░░░ · Fable 5.2\n"
        );
        assert_eq!(
            line("Fable 5.2", &five, "106", None),
            "context █████░░░░░ · 5h ████░░░░░░ · Fable 5.2\n"
        );
    }
}
