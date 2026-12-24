//! The option tags (#1505, D2 in docs/ask.md "Tags"): read off the end of an option's
//! description, so the popup can show the text apart from the agent's recommendation, risk
//! and undo.
//!
//! The parse is strict and guesses nothing. Each tag has the one form the doc's table gives:
//! the lower-case name, a colon, exactly one space and the value, as in `[risk: low]`. So
//! `[Risk: low]`, `[risk:low]`, `[risk:  low]`, `[ risk: low]` and an unknown name are not
//! tags. Only `rec`'s reason is trimmed, and it must not be empty after that. No tag value
//! holds `[` or `]`, since a group runs from its last `[` to the closing `]`. A group follows
//! spaces or line breaks (not a tab), or starts the description, and the spaces and line breaks
//! between groups and after the last one are not text. A `[qty: ...]` group is passed over and
//! stays in the text, moved after the rest with one space before it, until the bars read it.

/// An option's tags. A tag the agent did not give is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub rec: Option<String>,
    pub risk: Option<Risk>,
    pub undo: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Low,
    Medium,
    High,
}

/// Spaces and line breaks: what may come before a group, between groups and after the last.
const GAP: [char; 2] = [' ', '\n'];

/// The description's text before its tags, trimmed of trailing spaces and line breaks, and the
/// tags. The groups are read from the end; the first that is not a well-formed tag, or repeats
/// one already read, stops the parse, and it stays text with everything before it. A `qty`
/// group is passed over and stays in the text, after the rest, a space before each.
pub fn option_tags(description: &str) -> (String, Tags) {
    let mut tags = Tags::default();
    let mut kept = vec![];
    let mut rest = description.trim_end_matches(GAP);
    while let Some(open) = rest.rfind('[') {
        if !rest.ends_with(']') || (open > 0 && !rest[..open].ends_with(GAP)) {
            break;
        }
        let inner = &rest[open + 1..rest.len() - 1];
        if inner.starts_with("qty: ") {
            kept.push(&rest[open..]);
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

#[cfg(test)]
mod tests {
    use super::*;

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
    /// in the text, after the rest, and the tags around it are read. A malformed one is passed
    /// over too, and one after a group that stops the parse stays after it.
    #[test]
    fn a_qty_group_stays_text_and_the_parse_goes_on() {
        let high = Tags {
            risk: Some(Risk::High),
            ..Tags::default()
        };
        let both = Tags {
            undo: Some(false),
            risk: Some(Risk::High),
            ..Tags::default()
        };
        let rows = [
            ("Go [qty: files 3] [risk: high]", "Go [qty: files 3]", high.clone()),
            ("Go [risk: high] [qty: files 3]", "Go [qty: files 3]", high.clone()),
            ("Go [undo: no] [qty: files 3] [risk: high]", "Go [qty: files 3]", both),
            ("Go [qty: a 1] [risk: high] [qty: b 2]", "Go [qty: a 1] [qty: b 2]", high.clone()),
            ("Go [qty: Size 5 s] [risk: high]", "Go [qty: Size 5 s]", high),
            ("Go [note] [qty: a 1]", "Go [note] [qty: a 1]", Tags::default()),
            ("[qty: files 3]", "[qty: files 3]", Tags::default()),
        ];
        for (d, text, want) in rows {
            assert_eq!(option_tags(d), (text.to_string(), want), "{d}");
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
}
