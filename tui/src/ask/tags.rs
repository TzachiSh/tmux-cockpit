//! The option tags (#1505, D2 in docs/ask.md "Tags"): read off the end of an option's
//! description, so the popup can show the text apart from the agent's recommendation, risk,
//! undo and quantity, and draw bars when the quantities compare.
//!
//! The parse is strict and guesses nothing. Each tag has the one form the doc's table gives:
//! the lower-case name, a colon, exactly one space and the value, as in `[risk: low]`. So
//! `[Risk: low]`, `[risk:low]`, `[risk:  low]`, `[ risk: low]` and an unknown name are not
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
    match name {
        "rec" => set(&mut t.rec, rec(value)),
        "risk" => set(&mut t.risk, risk(value)),
        "undo" => set(&mut t.undo, undo(value)),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A well-formed qty as `[qty: <name> <text><unit>]` writes it.
    fn q(name: &str, text: &str, unit: &str) -> Qty {
        Qty {
            name: name.into(),
            value: text.parse().unwrap(),
            text: text.into(),
            unit: unit.into(),
            group: format!("[qty: {name} {text}{unit}]"),
        }
    }

    /// A fixed-seed xorshift, as tui/tests/ask_popup.rs's.
    struct Rng(u64);

    impl Rng {
        fn bits(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// A number in `lo..=hi`.
        fn range(&mut self, lo: usize, hi: usize) -> usize {
            lo + (self.bits() % (hi - lo + 1) as u64) as usize
        }

        fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.range(0, from.len() - 1)]
        }
    }

    /// #1505: each tag alone, with each of its values, is read off the end, and the text
    /// before it is kept.
    #[test]
    fn each_tag_alone_is_read() {
        let rows = [
            (
                "[rec: CI green at the head]",
                Tags {
                    rec: Some("CI green at the head".into()),
                    ..Tags::default()
                },
            ),
            (
                "[rec:  padded reason  ]",
                Tags {
                    rec: Some("padded reason".into()),
                    ..Tags::default()
                },
            ),
            (
                "[risk: low]",
                Tags {
                    risk: Some(Risk::Low),
                    ..Tags::default()
                },
            ),
            (
                "[risk: medium]",
                Tags {
                    risk: Some(Risk::Medium),
                    ..Tags::default()
                },
            ),
            (
                "[risk: high]",
                Tags {
                    risk: Some(Risk::High),
                    ..Tags::default()
                },
            ),
            (
                "[undo: yes]",
                Tags {
                    undo: Some(true),
                    ..Tags::default()
                },
            ),
            (
                "[undo: no]",
                Tags {
                    undo: Some(false),
                    ..Tags::default()
                },
            ),
        ];
        for (tag, want) in rows {
            assert_eq!(option_tags(&format!("Merge it {tag}")), ("Merge it".to_string(), want), "{tag}");
        }
    }

    /// #1505: the three tags together are read in each of their 6 orders.
    #[test]
    fn all_three_tags_read_in_any_order() {
        const TAGS: [&str; 3] = ["[rec: the safe one]", "[risk: medium]", "[undo: no]"];
        let want = Tags {
            rec: Some("the safe one".into()),
            risk: Some(Risk::Medium),
            undo: Some(false),
            qty: None,
        };
        for n in 0..6 {
            let (mut pool, mut k, mut order) = (TAGS.to_vec(), n, Vec::new());
            while !pool.is_empty() {
                let len = pool.len();
                order.push(pool.remove(k % len));
                k /= len;
            }
            let d = format!("Keep the lane {}", order.join(" "));
            assert_eq!(option_tags(&d), ("Keep the lane".to_string(), want.clone()), "{d}");
        }
    }

    /// #1505 review: a `qty` group before, between or after the others is passed over and stays
    /// in the text, after the rest, and the tags around it are read. The last well-formed one is
    /// read into `qty`; a malformed one is passed over too, and one after a group that stops the
    /// parse stays after it.
    #[test]
    fn a_qty_group_stays_text_and_the_parse_goes_on() {
        let tags = |risk: Option<Risk>, undo: Option<bool>, qty: Option<Qty>| Tags {
            risk,
            undo,
            qty,
            ..Tags::default()
        };
        let high = Some(Risk::High);
        let rows = [
            (
                "Go [qty: files 3] [risk: high]",
                "Go [qty: files 3]",
                tags(high, None, Some(q("files", "3", ""))),
            ),
            (
                "Go [risk: high] [qty: files 3]",
                "Go [qty: files 3]",
                tags(high, None, Some(q("files", "3", ""))),
            ),
            (
                "Go [undo: no] [qty: files 3] [risk: high]",
                "Go [qty: files 3]",
                tags(high, Some(false), Some(q("files", "3", ""))),
            ),
            (
                "Go [qty: a 1] [risk: high] [qty: b 2]",
                "Go [qty: a 1] [qty: b 2]",
                tags(high, None, Some(q("b", "2", ""))),
            ),
            (
                "Go [qty: a 1s] [qty: a 2s]",
                "Go [qty: a 1s] [qty: a 2s]",
                tags(None, None, Some(q("a", "2", "s"))),
            ),
            ("Go [qty: Size 5 s] [risk: high]", "Go [qty: Size 5 s]", tags(high, None, None)),
            (
                "Go [note] [qty: a 1]",
                "Go [note] [qty: a 1]",
                tags(None, None, Some(q("a", "1", ""))),
            ),
            ("[qty: files 3]", "[qty: files 3]", tags(None, None, Some(q("files", "3", "")))),
        ];
        for (d, text, want) in rows {
            assert_eq!(option_tags(d), (text.to_string(), want), "{d}");
        }
    }

    /// #1505: each well-formed qty form is read, its number as written, and its group stays in
    /// the text.
    #[test]
    fn a_well_formed_qty_is_read() {
        for (tag, want) in [
            ("[qty: p-95_ms 12.5ms]", q("p-95_ms", "12.5", "ms")),
            ("[qty: size 007.50mb]", q("size", "007.50", "mb")),
            ("[qty: files 3]", q("files", "3", "")),
            ("[qty: cpu 40%]", q("cpu", "40", "%")),
        ] {
            let d = format!("Merge it {tag}");
            let (text, t) = option_tags(&d);
            assert_eq!((text.as_str(), t.qty), (d.as_str(), Some(want)), "{tag}");
        }
    }

    /// #1505: a malformed qty is no `qty`, and its group stays in the text.
    #[test]
    fn a_malformed_qty_is_not_read() {
        let mut rows: Vec<String> = [
            "[qty: 9x 5s]",
            "[qty: Size 5s]",
            "[qty: a.b 5s]",
            "[qty: size .5s]",
            "[qty: size 5.s]",
            "[qty: size 5.5.5s]",
            "[qty: size s]",
            "[qty: size 5S]",
            "[qty: size 5 s]",
            "[qty: size  5s]",
            "[qty:  size 5s]",
            "[qty: size]",
            "[qty: size -5s]",
        ]
        .map(String::from)
        .to_vec();
        rows.push(format!("[qty: size {}]", "9".repeat(400)));
        for bad in rows {
            let d = format!("Go {bad}");
            assert_eq!(option_tags(&d), (d.clone(), Tags::default()), "{d}");
        }
    }

    /// #1505 review: a line break before, between or after the groups is as a space, so a group
    /// on the line under the text is read.
    #[test]
    fn a_line_break_before_a_group_is_a_space() {
        let want = Tags {
            rec: Some("CI green".into()),
            risk: Some(Risk::High),
            ..Tags::default()
        };
        for d in [
            "squash-merge it at the head\n[risk: high] [rec: CI green]",
            "squash-merge it at the head [risk: high]\n[rec: CI green]",
            "squash-merge it at the head\n[risk: high]\n[rec: CI green]\n",
        ] {
            assert_eq!(option_tags(d), ("squash-merge it at the head".to_string(), want.clone()), "{d:?}");
        }
    }

    /// #1505: a description with no tags comes back whole, with no tags. `[easiest]` is no tag:
    /// the owner dropped it, as an easiest option claims a low risk the agent did not tag.
    #[test]
    fn text_with_no_tags_is_kept_whole() {
        for d in [
            "",
            "Squash-merge it now",
            "Merge it, then [see] why",
            "ends with a bracket ]",
            "rec: risk: low",
            "Go [easiest]",
        ] {
            assert_eq!(option_tags(d), (d.to_string(), Tags::default()), "{d:?}");
        }
    }

    /// #1505: a malformed group stops the parse and stays text, and the tag after it is
    /// still read.
    #[test]
    fn a_malformed_tag_stops_the_parse_and_stays_text() {
        let want = Tags {
            undo: Some(true),
            ..Tags::default()
        };
        for bad in [
            "[risk: huge]",
            "[risk: Low]",
            "[risk:  low]",
            "[risk:low]",
            "[undo: maybe]",
            "[rec: ]",
            "[rec:    ]",
            "[rec: a]b]",
            "[rec: see [1]]",
            "[qty:  size 5s]",
        ] {
            let d = format!("Go {bad} [undo: yes]");
            assert_eq!(option_tags(&d), (format!("Go {bad}"), want.clone()), "{d}");
        }
    }

    /// #1505: a group that does not follow a space, or start the description, stays text
    /// with everything before it.
    #[test]
    fn a_group_glued_to_the_text_before_it_stays_text() {
        for d in [
            "Go[undo: yes]",
            "[risk: low][undo: yes]",
            "Go [risk: low][undo: yes]",
            "Go\t[undo: yes]",
            "中文[undo: yes]",
        ] {
            assert_eq!(option_tags(d), (d.to_string(), Tags::default()), "{d:?}");
        }
    }

    /// #1505: an unknown tag, or a known one in the wrong case or spacing, stays text, and so
    /// do the tags before it.
    #[test]
    fn an_unknown_tag_stays_text_with_everything_before_it() {
        let want = Tags {
            risk: Some(Risk::High),
            ..Tags::default()
        };
        for bad in [
            "[cockpit: merge pr=1]",
            "[Risk: low]",
            "[RISK: low]",
            "[note]",
            "[]",
            "[risk : low]",
            "[ risk: low]",
        ] {
            let d = format!("Go [undo: yes] {bad} [risk: high]");
            assert_eq!(option_tags(&d), (format!("Go [undo: yes] {bad}"), want.clone()), "{d}");
        }
    }

    /// #1505: a tag given twice is read from the end once; the earlier copy stays text.
    #[test]
    fn a_doubled_tag_stops_the_parse_at_the_earlier_copy() {
        let rows = [
            (
                "[rec: one]",
                "[rec: two]",
                Tags {
                    rec: Some("two".into()),
                    ..Tags::default()
                },
            ),
            (
                "[risk: low]",
                "[risk: high]",
                Tags {
                    risk: Some(Risk::High),
                    ..Tags::default()
                },
            ),
            (
                "[undo: no]",
                "[undo: yes]",
                Tags {
                    undo: Some(true),
                    ..Tags::default()
                },
            ),
        ];
        for (first, second, want) in rows {
            let d = format!("Go {first} {second}");
            assert_eq!(option_tags(&d), (format!("Go {first}"), want), "{d}");
        }
    }

    /// #1505: tags in the middle of the text are text; only the ones at the end are read.
    #[test]
    fn brackets_in_the_middle_are_text() {
        let d = "Pick [risk: high] only if [rec: fast] fails [undo: yes]";
        let want = Tags {
            undo: Some(true),
            ..Tags::default()
        };
        assert_eq!(option_tags(d), ("Pick [risk: high] only if [rec: fast] fails".to_string(), want));
    }

    /// #1505: a description of tags alone leaves empty text.
    #[test]
    fn a_description_of_only_tags_leaves_no_text() {
        let want = Tags {
            risk: Some(Risk::Low),
            undo: Some(true),
            ..Tags::default()
        };
        assert_eq!(option_tags("[undo: yes] [risk: low]"), (String::new(), want));
        assert_eq!(
            option_tags("[undo: no]"),
            (
                String::new(),
                Tags {
                    undo: Some(false),
                    ..Tags::default()
                }
            )
        );
    }

    /// #1505: spaces after the tags, between them and before them are not text.
    #[test]
    fn trailing_spaces_are_trimmed() {
        let want = Tags {
            undo: Some(true),
            ..Tags::default()
        };
        assert_eq!(option_tags("Go   [undo: yes]   "), ("Go".to_string(), want));
        assert_eq!(option_tags("Go  "), ("Go".to_string(), Tags::default()));
    }

    /// #1505: wide characters in the text and in a reason are kept as they are.
    #[test]
    fn wide_characters_stay_in_the_text() {
        let want = Tags {
            rec: Some("中文 reason".into()),
            risk: Some(Risk::Low),
            ..Tags::default()
        };
        assert_eq!(
            option_tags("合并 😀 now [rec: 中文 reason] [risk: low]"),
            ("合并 😀 now".to_string(), want)
        );
    }

    /// #1505: generated text, with each tag present or not, in any order, one or two spaces
    /// apart and up to two after, comes back as the text and the tags, a `qty` after the text.
    /// The words hold brackets but no colon, so the text never ends in a tag.
    #[test]
    fn generated_text_and_tags_round_trip() {
        const WORDS: [&str; 8] = ["go", "merge", "中文", "😀", "a[b", "c]", "[risk", "low"];
        let mut r = Rng(0x1505_d2d2);
        for _ in 0..500 {
            let n = r.range(1, 6);
            let text = (0..n).map(|_| r.pick(&WORDS)).collect::<Vec<_>>().join(" ");
            let mut want = Tags::default();
            let mut groups = Vec::new();
            let mut shown = text.clone();
            if r.range(0, 1) == 1 {
                let why = r.pick(&["CI green", "the 中文 path", "x"]);
                want.rec = Some(why.to_string());
                groups.push(format!("[rec: {why}]"));
            }
            if r.range(0, 1) == 1 {
                let (name, risk) = [("low", Risk::Low), ("medium", Risk::Medium), ("high", Risk::High)][r.range(0, 2)];
                want.risk = Some(risk);
                groups.push(format!("[risk: {name}]"));
            }
            if r.range(0, 1) == 1 {
                let yes = r.range(0, 1) == 1;
                want.undo = Some(yes);
                groups.push(format!("[undo: {}]", if yes { "yes" } else { "no" }));
            }
            if r.range(0, 1) == 1 {
                let name = r.pick(&["size", "p-95", "cost_usd"]);
                let whole = r.range(0, 999);
                let frac = r.pick(&["", ".5", ".25", ".75"]);
                let unit = r.pick(&["", "s", "%", "kb"]);
                let g = format!("[qty: {name} {whole}{frac}{unit}]");
                want.qty = Some(q(name, &format!("{whole}{frac}"), unit));
                shown = format!("{text} {g}");
                groups.push(g);
            }
            for i in (1..groups.len()).rev() {
                let j = r.range(0, i);
                groups.swap(i, j);
            }
            let mut d = text.clone();
            for g in &groups {
                d.push_str(&" ".repeat(r.range(1, 2)));
                d.push_str(g);
            }
            d.push_str(&" ".repeat(r.range(0, 2)));
            assert_eq!(option_tags(&d), (shown, want), "{d}");
        }
    }

    /// #1505: the largest value gets BAR_MAX and the others scale to it, rounded half up;
    /// 0 gets 0.
    #[test]
    fn bars_scale_so_the_largest_gets_bar_max() {
        let qs = [
            q("lines", "160", "l"),
            q("lines", "3", "l"),
            q("lines", "7", "l"),
            q("lines", "0", "l"),
            q("lines", "100", "l"),
        ];
        let refs: Vec<Option<&Qty>> = qs.iter().map(Some).collect();
        assert_eq!(bars(&refs), Some(vec![BAR_MAX, 2, 4, 0, 50]));
    }

    /// #1505: a value too small to round to an eighth still gets one.
    #[test]
    fn a_tiny_value_gets_one_eighth() {
        let (big, tiny) = (q("cost", "1000", "usd"), q("cost", "0.01", "usd"));
        assert_eq!(bars(&[Some(&big), Some(&tiny)]), Some(vec![BAR_MAX, 1]));
    }

    /// #1505 review: a value whose scaled length passes f64's range still gets `BAR_MAX`, not a
    /// saturated `u16`.
    #[test]
    fn a_huge_value_gets_bar_max() {
        let (huge, small) = (q("size", &"9".repeat(307), "kb"), q("size", "3", "kb"));
        assert_eq!(bars(&[Some(&huge), Some(&small)]), Some(vec![BAR_MAX, 1]));
    }

    /// #1505: quantities of two names give no bars.
    #[test]
    fn two_names_give_no_bars() {
        let (a, b) = (q("size", "3", "kb"), q("lines", "4", "kb"));
        assert_eq!(bars(&[Some(&a), Some(&b)]), None);
    }

    /// #1505: quantities of two units give no bars.
    #[test]
    fn two_units_give_no_bars() {
        let (a, b) = (q("size", "3", "kb"), q("size", "4", "mb"));
        assert_eq!(bars(&[Some(&a), Some(&b)]), None);
    }

    /// #1505: quantities with no unit give no bars.
    #[test]
    fn an_empty_unit_gives_no_bars() {
        let (a, b) = (q("files", "3", ""), q("files", "4", ""));
        assert_eq!(bars(&[Some(&a), Some(&b)]), None);
    }

    /// #1505: one option with no qty gives no bars to the others.
    #[test]
    fn a_missing_qty_gives_no_bars() {
        let (a, b) = (q("size", "3", "kb"), q("size", "4", "kb"));
        assert_eq!(bars(&[Some(&a), None, Some(&b)]), None);
    }

    /// #1505: a single option, or none, has nothing to compare and gets no bar.
    #[test]
    fn a_single_option_gets_no_bar() {
        let a = q("size", "3", "kb");
        assert_eq!(bars(&[Some(&a)]), None);
        assert_eq!(bars(&[]), None);
    }

    /// #1505: when every value is 0 there are no bars.
    #[test]
    fn all_zeros_give_no_bars() {
        let (a, b) = (q("size", "0", "kb"), q("size", "0", "kb"));
        assert_eq!(bars(&[Some(&a), Some(&b)]), None);
    }

    fn act(kind: ActionKind, args: &[(&str, &str)]) -> Option<Action> {
        Some(Action {
            kind,
            args: args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        })
    }

    /// #1506: each action's tag is read off the end of the question's text, and the text
    /// before it is kept.
    #[test]
    fn each_action_tag_is_read() {
        let rows = [
            ("[cockpit: merge pr=1234]", act(ActionKind::Merge, &[("pr", "1234")])),
            (
                "[cockpit: cleanup-lane branch=fix/a_b-1.2#3]",
                act(ActionKind::CleanupLane, &[("branch", "fix/a_b-1.2#3")]),
            ),
            ("[cockpit: continue-queue]", act(ActionKind::ContinueQueue, &[])),
        ];
        for (tag, want) in rows {
            let t = format!("Go on? {tag}");
            assert_eq!(question_action(&t), ("Go on?".to_string(), want), "{t}");
        }
    }

    /// #1506: a group that is not a well-formed action tag stays in the text, with no action.
    #[test]
    fn a_malformed_action_tag_stays_text() {
        for bad in [
            "[cockpit: deploy pr=1]",
            "[cockpit: merge]",
            "[cockpit: merge pr=12 pr=13]",
            "[cockpit: merge branch=x]",
            "[cockpit: merge pr=12 branch=x]",
            "[cockpit: merge pr=1a]",
            "[cockpit: merge pr=]",
            "[cockpit: merge PR=1]",
            "[cockpit: Merge pr=1]",
            "[cockpit: merge pr=1=2]",
            "[cockpit: cleanup-lane]",
            "[cockpit: cleanup-lane branch=a$b]",
            "[cockpit: cleanup-lane branch=a b]",
            "[cockpit: cleanup-lane 1x=a]",
            "[cockpit: continue-queue x=1]",
            "[cockpit:merge pr=1]",
            "[cockpit:  merge pr=1]",
            "[cockpit: merge  pr=1]",
            "[cockpit: merge pr=1 ]",
            "[ cockpit: merge pr=1]",
            "[Cockpit: merge pr=1]",
            "[cockpit merge pr=1]",
        ] {
            let t = format!("Go on? {bad}");
            assert_eq!(question_action(&t), (t.clone(), None), "{t}");
        }
    }

    /// #1506: of two action tags at the end, the last is read and the one before it stays text.
    #[test]
    fn of_two_action_tags_the_last_is_read() {
        assert_eq!(
            question_action("Go? [cockpit: merge pr=1] [cockpit: merge pr=2]"),
            ("Go? [cockpit: merge pr=1]".to_string(), act(ActionKind::Merge, &[("pr", "2")]))
        );
    }

    /// #1506: a tag glued to the word before it, or in the middle of the text, stays text.
    #[test]
    fn an_action_tag_not_at_the_end_stays_text() {
        for t in [
            "Go on?[cockpit: merge pr=1]",
            "Go [cockpit: merge pr=1] on?",
            "[cockpit: merge pr=1]x",
        ] {
            assert_eq!(question_action(t), (t.to_string(), None), "{t:?}");
        }
    }

    /// #1506: a line break before the tag, or spaces and line breaks after it, are not text.
    #[test]
    fn an_action_tag_after_a_line_break_is_read() {
        let want = act(ActionKind::Merge, &[("pr", "7")]);
        for t in [
            "Merge it?\n[cockpit: merge pr=7]",
            "Merge it? [cockpit: merge pr=7] \n",
            "Merge it?\n\n[cockpit: merge pr=7]",
        ] {
            assert_eq!(question_action(t), ("Merge it?".to_string(), want.clone()), "{t:?}");
        }
        assert_eq!(
            question_action("[cockpit: continue-queue]"),
            (String::new(), act(ActionKind::ContinueQueue, &[]))
        );
        assert_eq!(question_action("No tag here  \n"), ("No tag here".to_string(), None));
    }
}
