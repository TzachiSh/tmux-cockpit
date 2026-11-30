//! The W8 template's sections in an Explain answer (#935): which ones it holds, in
//! reply order, whether they come in the template's order, and whether its Options
//! block has the template's shape. Plain code on the answer the panel shows, run on
//! every Explain answer; no case passes or fails by it.
use cockpit_tui::highlight::{self, Part};

/// The template's sections, in the order an answer gives them: the lead (the answer
/// itself, with no heading), `Status:`, the flow (a mermaid fence), `What changed:`,
/// `Options:` and the `<prompt>` for the agent.
pub const NAMES: [&str; 6] = ["lead", "status", "flow", "changes", "options", "prompt"];

/// The headings that open a section, with its name. Headings stay in English.
const HEADINGS: [(&str, &str); 3] = [("Status:", "status"), ("What changed:", "changes"), ("Options:", "options")];

/// The most lines a lead has when a section follows it.
const LEAD_LINES: usize = 2;

/// `line` without its indent and the `#` and `*` marks a heading may carry before it.
fn label(line: &str) -> &str {
    line.trim_start().trim_start_matches(['#', '*', ' '])
}

/// The section `line` opens by its heading, which may have text after its colon.
fn heading(line: &str) -> Option<&'static str> {
    HEADINGS.iter().find(|(h, _)| label(line).starts_with(h)).map(|&(_, n)| n)
}

/// The heading that opens section `name`, `None` for a section that has none: the
/// lead, the flow and the prompt.
pub fn heading_of(name: &str) -> Option<&'static str> {
    HEADINGS.iter().find(|(_, n)| *n == name).map(|&(h, _)| h)
}

/// Where `lines`' sections start, in order: a heading outside any fence, or a fence
/// that draws as a flow ([`highlight::flow_body`]); and every fence's opening and
/// closing lines.
struct Scan {
    at: Vec<(usize, &'static str)>,
    fences: Vec<usize>,
}

fn scan(lines: &[&str]) -> Scan {
    let mut s = Scan {
        at: vec![],
        fences: vec![],
    };
    for p in highlight::split(lines) {
        match &p {
            Part::Prose(r) => s.at.extend(r.clone().filter_map(|i| heading(lines[i]).map(|n| (i, n)))),
            Part::Code(f) => {
                s.fences.extend(std::iter::once(f.open).chain(f.close));
                if highlight::flow_body(&p, lines).is_some() {
                    s.at.push((f.open, "flow"));
                }
            }
        }
    }
    s
}

/// The lead's lines in `lines`, scanned as `s`: the lines before the first section,
/// blank ones and a fence's opening and closing lines left out. At most
/// [`LEAD_LINES`] of them when a section follows, any number in a plain answer;
/// `None` when the answer has no lead.
fn lead_lines(lines: &[&str], s: &Scan) -> Option<Vec<usize>> {
    let first = s.at.first().map_or(lines.len(), |&(i, _)| i);
    let lead: Vec<usize> = (0..first)
        .filter(|&i| !lines[i].trim().is_empty() && !s.fences.contains(&i))
        .collect();
    let n = lead.len();
    (n > 0 && (s.at.is_empty() || n <= LEAD_LINES)).then_some(lead)
}

/// The lead's lines of `lines`, scanned as `s` ([`lead_lines`]), joined by newlines.
fn lead_text(lines: &[&str], s: &Scan) -> Option<String> {
    let lead = lead_lines(lines, s)?;
    Some(lead.iter().map(|&i| lines[i]).collect::<Vec<_>>().join("\n"))
}

/// Where section `k` of `s` ends in `lines`: at the next section's start, or at the
/// end of the answer.
fn end(lines: &[&str], s: &Scan, k: usize) -> usize {
    s.at.get(k + 1).map_or(lines.len(), |&(i, _)| i)
}

/// The sections `answer` holds, in reply order, by their [`NAMES`], the lead as
/// [`lead_lines`] finds it. `ready` is whether a `<prompt>` came back. The panel
/// shows it apart wherever it was written
/// ([`cockpit_tui::panel::parse::explain`]), so it comes last.
pub fn found(answer: &str, ready: bool) -> Vec<&'static str> {
    let lines: Vec<&str> = answer.lines().collect();
    let s = scan(&lines);
    let mut out = vec![];
    if lead_lines(&lines, &s).is_some() {
        out.push("lead");
    }
    out.extend(s.at.iter().map(|&(_, n)| n));
    if ready {
        out.push("prompt");
    }
    out
}

/// The lead's own lines of `answer`, as [`found`] reads them, joined by newlines:
/// empty when the answer has no lead.
pub fn lead(answer: &str) -> String {
    let lines: Vec<&str> = answer.lines().collect();
    lead_text(&lines, &scan(&lines)).unwrap_or_default()
}

/// Each section `answer` holds, in [`found`]'s order, with its own text: the lead's
/// lines ([`lead`]), each other section from its heading or fence to the next
/// section, and last the `<prompt>`, which the panel takes out of the answer
/// (`ready`).
pub fn bodies(answer: &str, ready: Option<&str>) -> Vec<(&'static str, String)> {
    let lines: Vec<&str> = answer.lines().collect();
    let s = scan(&lines);
    let mut out: Vec<(&'static str, String)> = lead_text(&lines, &s).map(|t| ("lead", t)).into_iter().collect();
    for (k, &(i, name)) in s.at.iter().enumerate() {
        out.push((name, lines[i..end(&lines, &s, k)].join("\n").trim_end().to_string()));
    }
    out.extend(ready.map(|r| ("prompt", r.to_string())));
    out
}

/// Whether `found` comes in the template's order, each section once.
pub fn in_order(found: &[&str]) -> bool {
    let at = |n: &str| NAMES.iter().position(|m| *m == n);
    found.windows(2).all(|w| at(w[0]) < at(w[1]))
}

/// Whether `answer`'s Options block has the template's shape: 2 or 3 `- ` lines,
/// then a `Pick:` line, then a `Switch if:` line before the next section. `None`
/// for an answer with no Options block.
pub fn options_shape(answer: &str) -> Option<bool> {
    let lines: Vec<&str> = answer.lines().collect();
    let s = scan(&lines);
    let k = s.at.iter().position(|&(_, n)| n == "options")?;
    let body: Vec<&str> = lines[s.at[k].0 + 1..end(&lines, &s, k)]
        .iter()
        .copied()
        .filter(|l| !l.trim().is_empty())
        .collect();
    let dashes = body.iter().take_while(|l| l.trim_start().starts_with("- ")).count();
    let pick = body.get(dashes).is_some_and(|l| label(l).starts_with("Pick:"));
    let switch = body.iter().skip(dashes + 1).any(|l| label(l).starts_with("Switch if:"));
    Some((2..=3).contains(&dashes) && pick && switch)
}
