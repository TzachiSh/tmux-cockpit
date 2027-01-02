//! The open ask's input as data (#1504): every question, header, option label,
//! description, preview and multiSelect, or the finished plan that waits for a yes (#3467). The text stays as the agent wrote it:
//! each view cleans what it draws.
use serde_json::Value;

/// One AskUserQuestion call: its `tool_use` id and its questions, in order. Or an ExitPlanMode call: its plan is the text of
/// one question, whose options are the answers that its window in the pane has ([`offered`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub use_id: String,
    pub questions: Vec<Question>,
    pub plan: bool,
}

/// One question: its text, its chip header, whether more than one option may be
/// picked, and its options in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub text: String,
    pub header: String,
    pub multi: bool,
    pub options: Vec<Choice>,
}

/// One option: its label, its description and the preview shown while it has focus.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: String,
    pub description: String,
    pub preview: Option<String>,
}

/// The ask `use_id`, read from its `input`: `None` on any missing or mistyped field,
/// never a panic. Only `preview` and `multiSelect` may be absent (a missing `multiSelect` is
/// `false`, #2855); counts are not checked.
pub fn parse(use_id: &str, input: &Value) -> Option<Ask> {
    let questions = input["questions"].as_array()?.iter().map(read_question).collect::<Option<_>>()?;
    Some(Ask {
        use_id: use_id.to_string(),
        questions,
        plan: false,
    })
}

/// The tool whose call hands in a finished plan.
pub const PLAN: &str = "ExitPlanMode";
/// The tool that asks questions.
pub const ASK: &str = "AskUserQuestion";

/// The ask `use_id` that the call of the tool `name` makes. `None` for another tool, and for an input it cannot read.
pub fn read(name: &str, use_id: &str, input: &Value) -> Option<Ask> {
    match name {
        ASK => parse(use_id, input),
        PLAN => Some(Ask {
            use_id: use_id.to_string(),
            questions: vec![Question {
                text: input["plan"].as_str().filter(|p| !p.trim().is_empty())?.to_string(),
                header: String::new(),
                multi: false,
                options: vec![],
            }],
            plan: true,
        }),
        _ => None,
    }
}

/// The yeses of Claude Code's window for a plan that the board gives, in its own words, and the mode that each one says.
/// The others, as the one that turns on bypass permissions, stay in the pane.
const YES: [(&str, &str); 3] = [
    ("Yes, and use auto mode", "auto"),
    ("Yes, auto-accept edits", "acceptEdits"),
    ("Yes, manually approve edits", "default"),
];

/// The mode an agent goes on in after the yes `label`.
pub fn mode(label: &str) -> Option<&'static str> {
    YES.iter().find(|(l, _)| *l == label).map(|(_, m)| *m)
}

/// What Claude Code's window for a plan asks.
const ASKS: &str = "Would you like to proceed?";

/// Whether `rows` are all that stands under the choices of that window: a hint, and the key line with the editor and the plan's
/// file. A narrow pane breaks them into more rows.
fn ends(rows: &[&str]) -> bool {
    let all = rows.join(" ");
    let all = all.strip_prefix("shift+tab to approve with this feedback ").unwrap_or(&all);
    let keys = all
        .strip_prefix("ctrl+g to edit in ")
        .and_then(|k| k.strip_suffix(" · esc to cancel"));
    keys.and_then(|k| k.split_once(" · "))
        .is_some_and(|(_, file)| file.ends_with(".md") && !file.contains(" · "))
}

/// The yeses that `plan`'s window has on a pane's `screen`: the numbered rows right under its question, the cursor on one of
/// them, whose words are one of [`YES`]. None where the window does not show.
///
/// An agent can write these rows too, and another view or dialog may cover the real window. So they count only where nothing but
/// the window's own last rows ([`ends`]) stands under them, and at most the border of the prompt. A plan that has the question in its own text gets none.
pub fn offered(plan: &str, screen: &str) -> Vec<Choice> {
    let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).collect::<String>().to_lowercase();
    let mut rows: Vec<&str> = screen.lines().map(str::trim).filter(|r| !r.is_empty()).collect();
    rows.pop_if(|r| r.starts_with('─') && r.ends_with('─'));
    let Some(asks) = rows.iter().rposition(|r| *r == ASKS) else {
        return vec![];
    };
    let choice = |r: &&str| {
        let (n, label) = r.trim_start_matches(['❯', ' ']).split_once(". ")?;
        let yes = YES.iter().find(|(l, _)| *l == label).map(|(l, _)| *l);
        (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some((r.starts_with('❯'), yes))
    };
    let choices: Vec<_> = rows[asks + 1..].iter().map_while(choice).collect();
    if !ends(&rows[asks + 1 + choices.len()..]) || !choices.iter().any(|(on, _)| *on) || letters(plan).contains(&letters(ASKS)) {
        return vec![];
    }
    let yes = choices.into_iter().filter_map(|(_, yes)| yes);
    yes.map(|label| Choice {
        label: label.to_string(),
        description: String::new(),
        preview: None,
    })
    .collect()
}

fn read_question(q: &Value) -> Option<Question> {
    Some(Question {
        text: q["question"].as_str()?.to_string(),
        header: q["header"].as_str()?.to_string(),
        // Claude Code's tool reference calls multiSelect optional, and real asks leave it out (#2855)
        multi: match q.get("multiSelect") {
            None => false,
            Some(m) => m.as_bool()?,
        },
        options: q["options"].as_array()?.iter().map(read_choice).collect::<Option<_>>()?,
    })
}

fn read_choice(o: &Value) -> Option<Choice> {
    let preview = match o.get("preview") {
        Some(p) => Some(p.as_str()?.to_string()),
        None => None,
    };
    Some(Choice {
        label: o["label"].as_str()?.to_string(),
        description: o["description"].as_str()?.to_string(),
        preview,
    })
}
