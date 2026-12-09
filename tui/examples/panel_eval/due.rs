//! The W8 due judge (#935): which of the template's sections the situation behind
//! an Explain answer calls for. It reads what the panel was sent and the answer's
//! lead lines only, so the sections the answer chose cannot steer it, and code then
//! sets that beside the sections the answer holds ([`super::sections::found`]). The
//! rule for each section is its own line of the template in `explain.txt`, read
//! as the panel reads it, an override included, so the judge never keeps a second
//! copy of it. A measure: no case passes or fails by it. Its template picker, its
//! composed text, its strict verdict lines and its quiet calls take the judge's own
//! words as arguments ([`compose`], [`verdicts`], [`ask_with`]), so another W8
//! section judge reads the template the same way.
use super::{judge, sections};
use cockpit_tui::panel::prompts;

/// The sections the judge is asked about on every answer, in the template's order.
/// The lead is always due: the template asks for it on every answer. `changes` is
/// asked about with no list too: its line asks for the list's items, so with none
/// its own rule says it is not due.
pub const ASKED: [&str; 5] = ["status", "flow", "changes", "options", "prompt"];

/// What the judge is, before the template's lines.
const INTRO: &str = "You check the situation behind one answer of a terminal helper. A user asked \
    the helper about a terminal window, and its answers follow a template of sections. Each \
    section below is given by its name and then the template line that says what goes in it and \
    when it belongs. For each section you are asked about, decide whether this situation calls \
    for it: whether the condition in its line holds for this question and this window. Judge \
    from what the helper was sent. The answer's opening lines show what it said first, not which \
    sections it wrote, so do not count a section as due because the answer has it.";

/// What the judge answers, after the template's lines.
const OUTRO: &str = "Answer with one line per section you are asked about, in the form name: YES \
    or name: NO, and nothing else.";

/// The tags of one call's input, which no field can close.
const TAGS: [&str; 2] = ["panel_input", "answer"];

/// How section `name`'s template line starts after its number: its heading in
/// quotes, or the words the lead's, the flow's and the prompt's lines open with.
fn line_start(name: &str) -> Result<String, String> {
    match name {
        "lead" => Ok("The answer".into()),
        "flow" => Ok("The flow".into()),
        "prompt" => Ok("The <prompt>".into()),
        _ => sections::heading_of(name)
            .map(|h| format!("\"{h}\""))
            .ok_or_else(|| format!("{name} is no section of the template")),
    }
}

/// The text of a numbered template line, `N. text`, `None` for any other line.
fn numbered(line: &str) -> Option<&str> {
    let (n, text) = line.split_once(". ")?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

/// The template line of each of `names` in `template`: the numbered line whose text
/// starts as [`line_start`] says. Exactly one line each, or an error that names the
/// section: a reworded template must not leave the judge on an old rule.
pub fn template_lines(template: &str, names: &[&str]) -> Result<Vec<String>, String> {
    names
        .iter()
        .map(|&name| {
            let start = line_start(name)?;
            one(template.lines().filter_map(numbered).filter(|t| t.starts_with(&start)), name)
        })
        .collect()
}

/// The one line of `template`'s rules (its lines before `<examples>`) that is no
/// numbered line and starts with `start`, or an error that names `what`: the form a
/// numbered line points to.
pub fn template_line_starting(template: &str, start: &str, what: &str) -> Result<String, String> {
    let rules = template.lines().take_while(|l| l.trim() != "<examples>");
    one(rules.filter(|l| numbered(l).is_none() && l.starts_with(start)), what)
}

/// The one line of `hits`, or an error that names `what`: a reworded template must
/// not leave a judge on an old rule.
fn one<'a>(mut hits: impl Iterator<Item = &'a str>, what: &str) -> Result<String, String> {
    match (hits.next(), hits.next()) {
        (Some(t), None) => Ok(t.to_string()),
        (None, _) => Err(format!("explain.txt has no template line for {what}")),
        (Some(_), Some(_)) => Err(format!("explain.txt has more than one template line for {what}")),
    }
}

/// explain.txt as the panel reads it ([`prompts::load`]): an override in the config
/// folder wins over the shipped text, so a judge reads the template lines the panel
/// was sent.
pub fn template() -> String {
    prompts::load(prompts::EXPLAIN_STEM, prompts::EXPLAIN).0
}

/// A judge's system text over `template`, explain.txt's text: `intro`, each of
/// `names` by name with its line of the template ([`template_lines`]), then `outro`.
pub fn compose(intro: &str, names: &[&str], outro: &str, template: &str) -> Result<String, String> {
    let lines = template_lines(template, names)?;
    let parts: Vec<String> = names.iter().zip(&lines).map(|(n, l)| format!("{n}: {l}")).collect();
    Ok(format!("{intro}\n\n{}\n\n{outro}", parts.join("\n")))
}

/// The due judge's system text over `template`: [`compose`] with [`INTRO`], each of
/// [`ASKED`], then [`OUTRO`].
pub fn system_from(template: &str) -> Result<String, String> {
    compose(INTRO, &ASKED, OUTRO, template)
}

/// [`system_from`] over [`template`], explain.txt as the panel reads it.
pub fn system() -> Result<String, String> {
    system_from(&template())
}

/// What one due call reads: the panel's own input as it was sent and the answer's
/// lead lines ([`sections::lead`]).
#[derive(Clone, Debug)]
pub struct Input {
    pub panel: String,
    pub lead: String,
}

/// The user prompt of one due call; [`system`] is its system prompt. No field can
/// close a [`TAGS`] part ([`judge::esc_tags`]): the answer is the panel's.
pub fn prompt(i: &Input) -> String {
    let lead = match i.lead.trim() {
        "" => "(none)".to_string(),
        l => judge::esc_tags(l, &TAGS),
    };
    format!(
        "<panel_input>\n{}\n</panel_input>\n<answer>\n{lead}\n</answer>\n\nSay which sections are due.",
        judge::esc_tags(i.panel.trim_end(), &TAGS)
    )
}

/// One section's verdict: its name, and true for the judge's yes word (due, for
/// the due judge).
pub type Due = (&'static str, bool);

/// The verdicts in `answer`, in the template's order ([`sections::NAMES`]): one
/// `name: <yes>|<no>` line for each of `asked`, in any order and case, with `#` or
/// `*` marks around it; `yes` and `no` are written in capitals, and `yes` reads as
/// true. A missing, repeated or unknown name, another value, or any other line is an
/// error, and no error quotes the answer, which may echo what the panel was sent. A
/// name outside `asked` gets the reason [`off_list`] gives.
pub fn verdicts(answer: &str, asked: &[&'static str], yes: &str, no: &str) -> Result<Vec<Due>, String> {
    let mut out: Vec<Due> = vec![];
    for line in answer.lines().map(|l| l.trim().trim_matches(['#', '*', ' '])) {
        if line.is_empty() {
            continue;
        }
        let Some((n, v)) = line.split_once(':') else {
            return Err(format!("a line that is not name: {yes} or {no}"));
        };
        let n = n.trim_end_matches(['#', '*', ' ']).to_ascii_lowercase();
        let Some(&name) = asked.iter().find(|a| **a == n) else {
            return Err(off_list(&n));
        };
        let v = v.trim().trim_matches(['#', '*', ' ']).to_ascii_uppercase();
        let value = if v == yes {
            true
        } else if v == no {
            false
        } else {
            return Err(format!("{name}: a value that is not {yes} or {no}"));
        };
        if out.iter().any(|(m, _)| *m == name) {
            return Err(format!("{name} twice"));
        }
        out.push((name, value));
    }
    if let Some(m) = asked.iter().find(|a| !out.iter().any(|(n, _)| n == *a)) {
        return Err(format!("no verdict for {m}"));
    }
    out.sort_by_key(|(n, _)| sections::NAMES.iter().position(|a| a == n));
    Ok(out)
}

/// Why a verdict line's name `n`, lowercased, is none of the call's: one of
/// [`sections::NAMES`] the call was not asked about, a section's own template words
/// written for its name ([`heading_words`]), or no section. The reason prints only
/// the section's name, in the template's spelling, never `n`, which may echo the case.
fn off_list(n: &str) -> String {
    if let Some(s) = sections::NAMES.iter().find(|s| **s == n) {
        return format!("{s}: a section it was not asked about");
    }
    match sections::NAMES.iter().find(|s| heading_words(s).is_some_and(|h| h == n)) {
        Some(s) => format!("{s}: its heading, not its name"),
        None => "a name that is not a section".into(),
    }
}

/// The words section `name`'s template line opens with ([`line_start`]), lowercased,
/// without quotes or a closing colon: `what changed` for `changes`, `the flow` for
/// `flow`.
fn heading_words(name: &str) -> Option<String> {
    line_start(name)
        .ok()
        .map(|w| w.trim_matches('"').trim_end_matches(':').to_ascii_lowercase())
}

/// The due verdicts in `answer` ([`verdicts`]): one `name: YES|NO` line for each of
/// `asked`, YES for due.
pub fn parse(answer: &str, asked: &[&'static str]) -> Result<Vec<Due>, String> {
    verdicts(answer, asked, "YES", "NO")
}

/// One answer's verdicts or why there are none, and what the call cost.
pub type Asked = (Result<Vec<Due>, String>, Option<f64>);

/// One quiet call for each user prompt of `inputs` ([`judge::ask_quiet`]), `jobs` at a
/// time ([`judge::each`]), each in a folder of its own under a scratch dir, with
/// `system` as the system prompt, written once as `<stem>.txt` there; answer `i` is
/// read by `parse(i, answer)`. Results in input order, with the hash of `system` and
/// of `frame`, the fixed part of every input ([`frame`]), for each judged row
/// ([`prompts::files_hash`]): a reworded template line, question or frame changes
/// it. With no text, the hash is `None` and every result is `system`'s error.
#[allow(clippy::too_many_arguments)]
pub fn ask_with(
    claude: &str,
    model: &str,
    system: Result<String, String>,
    stem: &str,
    frame: &str,
    inputs: &[String],
    jobs: usize,
    parse: impl Fn(usize, &str) -> Result<Vec<Due>, String> + Sync,
) -> (Option<String>, Vec<Asked>) {
    let fail = |e: String| -> Vec<Asked> { inputs.iter().map(|_| (Err(e.clone()), None)).collect() };
    let text = match system {
        Ok(t) => t,
        Err(e) => return (None, fail(e)),
    };
    let hash = Some(prompts::files_hash(&[text.as_str(), frame]));
    let root = match judge::Scratch::new() {
        Ok(r) => r,
        Err(e) => return (hash, fail(e)),
    };
    let file = root.0.join(format!("{stem}.txt"));
    if let Err(e) = std::fs::write(&file, text) {
        return (hash, fail(format!("{}: {e}", file.display())));
    }
    let asked = judge::each(inputs.len(), jobs, |i| {
        let (answer, usd) = judge::ask_quiet(claude, model, &inputs[i], &file, &root.0.join(format!("d{i}")));
        (answer.and_then(|a| parse(i, a.as_str())), usd)
    });
    (hash, asked)
}

/// The fixed part of every due call's user prompt: [`prompt`] with empty fields, its
/// tags, the empty lead's `(none)` and its closing question. [`ask_with`] hashes it
/// with the system text, so rows from before and after a change to it never share a
/// hash.
pub fn frame() -> String {
    prompt(&Input {
        panel: String::new(),
        lead: String::new(),
    })
}

/// The due calls for `inputs` ([`ask_with`]): [`system`] in `sections-due.txt`, one
/// [`prompt`] each, read by [`parse`] for each of [`ASKED`], the sections [`system`]
/// gives a rule for.
pub fn ask_all(claude: &str, model: &str, inputs: &[Input], jobs: usize) -> (Option<String>, Vec<Asked>) {
    let asks: Vec<String> = inputs.iter().map(prompt).collect();
    ask_with(claude, model, system(), "sections-due", &frame(), &asks, jobs, |_, a| {
        parse(a, &ASKED)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #935 W8: the judge's text takes each asked section's rule from explain.txt's
    /// own template line, found by how the line starts, and a template that lacks
    /// one, or has it twice, is an error rather than a judge on no rule. It reads
    /// the shipped text here: [`system`] would read the caller's override.
    #[test]
    fn the_judge_text_takes_each_rule_from_the_template() {
        let text = system_from(prompts::EXPLAIN).unwrap();
        let starts: Vec<String> = ASKED.iter().map(|n| line_start(n).unwrap()).collect();
        let shipped: Vec<&str> = prompts::EXPLAIN
            .lines()
            .filter_map(numbered)
            .filter(|t| starts.iter().any(|s| t.starts_with(s.as_str())))
            .collect();
        assert_eq!(shipped.len(), ASKED.len(), "{shipped:?}");
        for l in &shipped {
            assert!(text.contains(l), "{l}: {text}");
        }
        let stand_in = "1. The answer. Always.\n2. \"Status:\" then the screen. When asked.\n\
            3. The flow below, for a hand-off.\n5. \"Options:\" then ways. When two.\n\
            6. The <prompt> below, when a message.\n";
        let named = template_lines(stand_in, &["status", "flow", "options", "prompt"]).unwrap();
        assert_eq!(named[0], "\"Status:\" then the screen. When asked.");
        assert_eq!(
            template_lines(stand_in, &ASKED),
            Err("explain.txt has no template line for changes".to_string())
        );
        let twice = format!("{stand_in}7. \"Status:\" again.\n");
        let want = Err("explain.txt has more than one template line for status".to_string());
        assert_eq!(template_lines(&twice, &["status"]), want);
    }

    /// #935 W8: a verdict line is read in any case and with `#` or `*` marks around
    /// its name or value, and a blank line is skipped.
    #[test]
    fn parse_reads_any_case_and_marks_and_skips_blank_lines() {
        let asked = ["status", "flow", "options", "prompt"];
        let want = vec![("status", true), ("flow", false), ("options", false), ("prompt", true)];
        assert_eq!(parse("**Status**: yes\n\n# Flow: No\nOPTIONS: NO\nprompt: *YES*", &asked), Ok(want));
    }

    /// #935 W8: a line that is no `name: YES|NO` verdict is an error, though every
    /// asked section has its verdict beside it.
    #[test]
    fn parse_refuses_a_line_that_is_no_verdict() {
        let asked = ["status", "flow", "options", "prompt"];
        let got = parse("Here they are.\nstatus: YES\nflow: NO\noptions: NO\nprompt: YES", &asked);
        assert_eq!(got, Err("a line that is not name: YES or NO".to_string()));
    }

    /// #935 W8: a section of the template the call was not asked about is named in
    /// the error, in the template's own spelling. Any other name is not: a word that
    /// is not a section could echo the case, so the error never prints it.
    #[test]
    fn a_known_section_out_of_the_list_is_named_and_an_unknown_name_is_not() {
        let asked = ["status", "flow", "options", "prompt"];
        let known = parse("status: YES\nflow: NO\n**CHANGES**: NO\noptions: NO\nprompt: YES", &asked);
        assert_eq!(known, Err("changes: a section it was not asked about".to_string()));
        let unknown = parse("status: YES\nzz-leak: NO\nflow: NO\noptions: NO\nprompt: YES", &asked);
        assert_eq!(unknown, Err("a name that is not a section".to_string()));
    }

    /// #935 W8: a section's own template words written for its name, its heading or
    /// the words its line opens with, are named as such, by the section's name: the
    /// template's words, never the answer's.
    #[test]
    fn a_heading_written_for_a_name_is_named_by_its_section() {
        let asked = ["status", "flow", "changes", "options", "prompt"];
        let heading = parse("status: YES\nflow: NO\n**What Changed**: NO\noptions: NO\nprompt: YES", &asked);
        assert_eq!(heading, Err("changes: its heading, not its name".to_string()));
        let opening = parse("status: YES\nThe flow: NO\nchanges: NO\noptions: NO\nprompt: YES", &asked);
        assert_eq!(opening, Err("flow: its heading, not its name".to_string()));
    }

    /// #935 W8: the due frame, which each row's hash covers, is the call's user prompt
    /// with empty fields, word for word.
    #[test]
    fn the_frame_is_the_prompt_with_empty_fields() {
        let want = "<panel_input>\n\n</panel_input>\n<answer>\n(none)\n</answer>\n\nSay which sections are due.";
        assert_eq!(frame(), want);
    }
}
