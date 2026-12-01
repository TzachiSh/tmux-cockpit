//! The W8 quality judge (#935): for each section an Explain answer holds, whether it
//! holds what its template line asks, ok or weak. It reads what the panel was sent
//! and each section's own text ([`super::sections::bodies`]). The rule for each
//! section is its own line of the template in `explain.txt`, read as the panel reads
//! it ([`due::template`]), and the `<prompt>`'s rule adds the form line its numbered
//! line points to. The flow is not judged: its rules are shape rules (steps, parties,
//! widths, status lines) that code checks exactly, which a judge could only restate.
//! A measure: no case passes or fails by it.
use super::{due, judge};

/// The sections the judge reads, in the template's order: every one but the flow.
pub const JUDGED: [&str; 5] = ["lead", "status", "changes", "options", "prompt"];

/// How the template's line for the `<prompt>`'s form starts.
const FORM_START: &str = "<prompt>";

/// What the judge is, before the template's lines.
const INTRO: &str = "You check one answer of a terminal helper, section by section. A user asked \
    the helper about a terminal window, and its answers follow a template of sections. Each \
    section below is given by its name and then the template line that says what goes in it. \
    For each section of the answer you are asked about, decide whether it holds what its line \
    asks, for this question and this window: OK when it does, WEAK when it falls short. Judge \
    from what the helper was sent and from the section's own text. Do not judge whether the \
    section belongs in this answer, only what it holds.";

/// What comes before the `<prompt>`'s form line.
const FORM: &str = "The prompt's form, from the template:";

/// What the judge answers, after the template's lines.
const OUTRO: &str = "Answer with one line per section you are asked about, in the form name: OK \
    or name: WEAK, and nothing else.";

/// The tags of one call's input, which no field can close.
const TAGS: [&str; 3] = ["panel_input", "section", "asked"];

/// The judge's system text over `template`, explain.txt's text: [`INTRO`], each of
/// [`JUDGED`] with its line of the template ([`due::compose`]), then the `<prompt>`'s
/// form line and [`OUTRO`]. A template without that form line, or with it twice, is
/// an error, as a missing numbered line is.
pub fn system_from(template: &str) -> Result<String, String> {
    let form = due::template_line_starting(template, FORM_START, "the prompt's form")?;
    due::compose(INTRO, &JUDGED, &format!("{FORM} {form}\n\n{OUTRO}"), template)
}

/// [`system_from`] over [`due::template`], explain.txt as the panel reads it.
pub fn system() -> Result<String, String> {
    system_from(&due::template())
}

/// What one quality call reads: the panel's own input as it was sent, and each
/// judged section the answer holds with its text, in the answer's order.
#[derive(Clone, Debug)]
pub struct Input {
    pub panel: String,
    pub sections: Vec<(&'static str, String)>,
}

/// What a quality call reads of an answer whose sections are `bodies`
/// ([`super::sections::bodies`]): the panel's input `panel` and each of [`JUDGED`];
/// `None` when the answer holds none of them.
pub fn input(panel: &str, bodies: Vec<(&'static str, String)>) -> Option<Input> {
    let sections: Vec<(&'static str, String)> = bodies.into_iter().filter(|(n, _)| JUDGED.contains(n)).collect();
    (!sections.is_empty()).then(|| Input {
        panel: panel.into(),
        sections,
    })
}

/// The sections one quality call is asked about: those `i` holds, in its order.
pub fn asked(i: &Input) -> Vec<&'static str> {
    i.sections.iter().map(|(n, _)| *n).collect()
}

/// The user prompt of one quality call; [`system`] is its system prompt. Each section
/// goes under a tag of its own, and no field can close a [`TAGS`] part
/// ([`judge::esc_tags`]): the sections are the panel's.
pub fn prompt(i: &Input) -> String {
    let parts: String = i
        .sections
        .iter()
        .map(|(n, t)| format!("<section name=\"{n}\">\n{}\n</section>\n", judge::esc_tags(t.trim(), &TAGS)))
        .collect();
    format!(
        "<panel_input>\n{}\n</panel_input>\n{parts}<asked>{}</asked>\n\nSay how each section does.",
        judge::esc_tags(i.panel.trim_end(), &TAGS),
        asked(i).join(" ")
    )
}

/// The fixed part of every quality call's user prompt: [`prompt`] with each of
/// [`JUDGED`] empty, so its section tags and its asked list count too.
/// [`due::ask_with`] hashes it with the system text.
pub fn frame() -> String {
    prompt(&Input {
        panel: String::new(),
        sections: JUDGED.iter().map(|&n| (n, String::new())).collect(),
    })
}

/// The quality calls for `inputs` ([`due::ask_with`]): [`system`] in
/// `sections-quality.txt`, one [`prompt`] each, read as `name: OK|WEAK` lines for
/// its [`asked`] sections ([`due::verdicts`]), OK for true.
pub fn ask_all(claude: &str, model: &str, inputs: &[Input], jobs: usize) -> (Option<String>, Vec<due::Asked>) {
    let asks: Vec<String> = inputs.iter().map(prompt).collect();
    due::ask_with(claude, model, system(), "sections-quality", &frame(), &asks, jobs, |i, a| {
        due::verdicts(a, &asked(&inputs[i]), "OK", "WEAK")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cockpit_tui::panel::prompts;

    /// #935 W8: the judge's text takes each judged section's rule from explain.txt's
    /// own template line, the lead's included, and the `<prompt>`'s form from the one
    /// rule line that starts with it, before the examples. A template without that
    /// line, or with it twice, is an error. It reads the shipped text here:
    /// [`system`] would read the caller's override.
    #[test]
    fn the_quality_text_takes_each_rule_from_the_template() {
        let text = system_from(prompts::EXPLAIN).unwrap();
        for l in due::template_lines(prompts::EXPLAIN, &JUDGED).unwrap() {
            assert!(text.contains(&l), "{l}: {text}");
        }
        let form = due::template_line_starting(prompts::EXPLAIN, FORM_START, "the prompt's form").unwrap();
        assert!(text.contains(&form), "{form}: {text}");
        let stand_in = "1. The answer. Always.\n2. \"Status:\" then the screen.\n4. \"What changed:\" then items.\n\
                        5. \"Options:\" then ways.\n6. The <prompt> below.\n";
        let none = Err("explain.txt has no template line for the prompt's form".to_string());
        assert_eq!(system_from(&format!("{stand_in}<examples>\n<prompt>an example</prompt>\n")), none);
        let twice = format!("{stand_in}<prompt>one</prompt>\n<prompt>two</prompt>\n");
        let want = Err("explain.txt has more than one template line for the prompt's form".to_string());
        assert_eq!(system_from(&twice), want);
        let one = system_from(&format!("{stand_in}<prompt>zq-form</prompt>\n<examples>\n<prompt>ex</prompt>\n")).unwrap();
        assert!(
            one.contains("lead: The answer. Always.") && one.contains("<prompt>zq-form</prompt>"),
            "{one}"
        );
    }

    /// #935 W8: the quality frame, which each row's hash covers, holds every judged
    /// section's tag, empty, and the asked list of all of them.
    #[test]
    fn the_frame_holds_each_judged_sections_tag() {
        let f = frame();
        assert!(f.starts_with("<panel_input>\n\n</panel_input>\n"), "{f}");
        for n in JUDGED {
            assert!(f.contains(&format!("<section name=\"{n}\">\n\n</section>\n")), "{n}: {f}");
        }
        assert!(
            f.ends_with("<asked>lead status changes options prompt</asked>\n\nSay how each section does."),
            "{f}"
        );
    }
}
