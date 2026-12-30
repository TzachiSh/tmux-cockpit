//! The option tags (#1505, D2 in docs/ask.md "Tags"): read off the end of an option's
//! description, so the popup can show the text apart from the agent's recommendation, risk,
//! undo and quantity, and draw bars when the quantities compare.
//!
//! The parse is strict and guesses nothing. Each tag has the one form the doc's table gives:
//! the name, a colon, exactly one space and the value, as in `[risk: low]`. `rec`, `risk` and `undo`
//! and the values of the last two may have capitals, so that `[risk: High]` is not lost. So
//! `[risk:low]`, `[risk:  low]`, `[ risk: low]` and an unknown name are not
//! tags. Only `rec`'s reason is trimmed, and it must not be empty after that. No tag value
//! holds `[` or `]`, since a group runs from its last `[` to the closing `]`. A group follows
//! spaces or line breaks (not a tab), or starts the description, and the spaces and line breaks
//! between groups and after the last one are not text. A `[qty: ...]` group is passed over: it
//! stays in the text, moved after the rest with one space before it, and the last well-formed one
//! is read into `qty`. The popup takes it out of the text only where it draws its bar. A `qty` is
//! a name, one space, then the number and the unit with nothing between them.
//!
//! The action tag (#1506, docs/ask.md "The action tag") ends a question's text: one group,
//! `[cockpit: <action> <key>=<value> ...]`, as strict as the option tags, with exactly the keys
//! its action takes. One that is not well formed stays in the text.

use crate::ask::rules::ActionKind;

/// The length in eighths of a cell of the largest bar: 10 cells.
pub const BAR_MAX: u16 = 80;

/// An option's tags. A tag the agent did not give is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub rec: Option<String>,
    pub risk: Option<Risk>,
    pub undo: Option<bool>,
    pub qty: Option<Qty>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Low,
    Medium,
    High,
}

/// `[qty: <name> <number><unit>]`: `<name>` is `[a-z][a-z0-9_-]*`, `<number>`
/// `[0-9]+(\.[0-9]+)?` and finite, `<unit>` `[a-z%]*`.
#[derive(Clone, Debug, PartialEq)]
pub struct Qty {
    pub name: String,
    pub value: f64,
    /// the number as the tag wrote it, which the popup prints
    pub text: String,
    pub unit: String,
    /// the whole group as the agent wrote it, which the text keeps until a bar takes its place
    pub group: String,
}

/// Spaces and line breaks: what may come before a group, between groups and after the last.
const GAP: [char; 2] = [' ', '\n'];

/// The description's text before its tags, trimmed of trailing spaces and line breaks, and the
/// tags. The groups are read from the end; the first that is not a well-formed tag, or repeats
/// one already read, stops the parse, and it stays text with everything before it. A `qty`
/// group is passed over and stays in the text, after the rest, a space before each, and the last
/// well-formed one is read into `qty`.
pub fn option_tags(description: &str) -> (String, Tags) {
    let mut tags = Tags::default();
    let mut kept = vec![];
    let mut rest = description.trim_end_matches(GAP);
    while let Some((open, inner)) = last_group(rest) {
        if let Some(v) = inner.strip_prefix("qty: ") {
            kept.push(&rest[open..]);
            if tags.qty.is_none() {
                tags.qty = qty(v, &rest[open..]);
            }
        } else if !take(&mut tags, inner) {
            break;
        }
        rest = rest[..open].trim_end_matches(GAP);
    }
    let mut text = rest.to_string();
    for g in kept.iter().rev() {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(g);
    }
    (text, tags)
}

/// The group at the end of `s`: where its `[` opens, and its inside. `s` ends in `]`, and its last
/// `[` starts `s` or follows a space or line break. None when `s` ends in no such group.
fn last_group(s: &str) -> Option<(usize, &str)> {
    let open = s.rfind('[')?;
    if !s.ends_with(']') || (open > 0 && !s[..open].ends_with(GAP)) {
        return None;
    }
    Some((open, &s[open + 1..s.len() - 1]))
}

/// Reads one group's inside into `t`: false when it is not a tag or `t` already holds it.
fn take(t: &mut Tags, inner: &str) -> bool {
    let Some((name, value)) = inner.split_once(": ") else {
        return false;
    };
    // a risk is not lost over a capital letter
    let low = value.to_ascii_lowercase();
    match name.to_ascii_lowercase().as_str() {
        "rec" => set(&mut t.rec, rec(value)),
        "risk" => set(&mut t.risk, risk(&low)),
        "undo" => set(&mut t.undo, undo(&low)),
        _ => false,
    }
}

/// Puts `v` in an empty `slot`: false when `v` is malformed or the slot is taken.
fn set<T>(slot: &mut Option<T>, v: Option<T>) -> bool {
    match v {
        Some(v) if slot.is_none() => {
            *slot = Some(v);
            true
        }
        _ => false,
    }
}

fn rec(v: &str) -> Option<String> {
    let why = v.trim();
    (!why.is_empty() && !why.contains(']')).then(|| why.to_string())
}

fn risk(v: &str) -> Option<Risk> {
    match v {
        "low" => Some(Risk::Low),
        "medium" => Some(Risk::Medium),
        "high" => Some(Risk::High),
        _ => None,
    }
}

fn undo(v: &str) -> Option<bool> {
    match v {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn qty(v: &str, group: &str) -> Option<Qty> {
    let (name, amount) = v.split_once(' ')?;
    let mut chars = name.chars();
    let named = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    let end = amount.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(amount.len());
    let (number, unit) = amount.split_at(end);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let numeric = match number.split_once('.') {
        Some((whole, frac)) => digits(whole) && digits(frac),
        None => digits(number),
    };
    if !(named && numeric && unit.chars().all(|c| c.is_ascii_lowercase() || c == '%')) {
        return None;
    }
    let value = number.parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some(Qty {
        name: name.to_string(),
        value,
        text: number.to_string(),
        unit: unit.to_string(),
        group: group.to_string(),
    })
}

/// One bar per option, in eighths of a cell, or `None` unless there are two options or
/// more, each with a qty, all of one name and one non-empty unit, and not all 0. The
/// largest value gets `BAR_MAX` and each other `value * BAR_MAX / largest`, rounded half
/// up; 0 gets 0 and any other value at least 1 and at most `BAR_MAX`.
pub fn bars(qtys: &[Option<&Qty>]) -> Option<Vec<u16>> {
    let qtys: Vec<&Qty> = qtys.iter().copied().collect::<Option<_>>()?;
    let first = qtys.first()?;
    if qtys.len() < 2 || first.unit.is_empty() || qtys.iter().any(|q| q.name != first.name || q.unit != first.unit) {
        return None;
    }
    let max = qtys.iter().map(|q| q.value).fold(0.0, f64::max);
    if max == 0.0 {
        return None;
    }
    let eighths = |v: f64| {
        if v == 0.0 {
            0
        } else {
            // a value past f64's range scales to infinity, which `as` saturates: clamp it
            ((v * f64::from(BAR_MAX) / max).round() as u16).clamp(1, BAR_MAX)
        }
    };
    Some(qtys.iter().map(|q| eighths(q.value)).collect())
}

/// What a question's action tag names: the action and its keys, as the tag wrote them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub kind: ActionKind,
    pub args: Vec<(String, String)>,
}

/// The question's text before its action tag, trimmed of trailing spaces and line breaks, and
/// the action. A group that is not a well-formed action tag stays in the text, with no action.
pub fn question_action(text: &str) -> (String, Option<Action>) {
    let rest = text.trim_end_matches(GAP);
    let tagged = last_group(rest).and_then(|(open, inner)| {
        let a = action(inner.strip_prefix("cockpit: ")?)?;
        Some((rest[..open].trim_end_matches(GAP), a))
    });
    match tagged {
        Some((before, a)) => (before.to_string(), Some(a)),
        None => (rest.to_string(), None),
    }
}

/// An action tag's inside after `cockpit: `: the action, then its keys one space apart, exactly
/// the ones it takes: `pr=<digits>` for `merge`, `branch=<value>` for `cleanup-lane`, none for
/// `continue-queue`.
fn action(inner: &str) -> Option<Action> {
    let mut words = inner.split(' ');
    let kind = ActionKind::from_name(words.next()?)?;
    let args: Vec<(String, String)> = words.map(arg).collect::<Option<_>>()?;
    let keys: Vec<&str> = args.iter().map(|(k, _)| k.as_str()).collect();
    let fits = match kind {
        ActionKind::Merge => keys == ["pr"] && args[0].1.bytes().all(|b| b.is_ascii_digit()),
        ActionKind::CleanupLane => keys == ["branch"],
        ActionKind::ContinueQueue => keys.is_empty(),
    };
    fits.then_some(Action { kind, args })
}

/// One `<key>=<value>`, `<value>` `[A-Za-z0-9._/#-]+`. The key is checked by `action`, which
/// takes only the exact names its action needs.
fn arg(word: &str) -> Option<(String, String)> {
    let (key, value) = word.split_once('=')?;
    let valued = !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || "._/#-".contains(c));
    valued.then(|| (key.to_string(), value.to_string()))
}
