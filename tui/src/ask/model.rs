//! The open ask's input as data (#1504): every question, header, option label,
//! description, preview and multiSelect. The text stays as the agent wrote it:
//! each view cleans what it draws.
use serde_json::Value;

/// One AskUserQuestion call: its `tool_use` id and its questions, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub use_id: String,
    pub questions: Vec<Question>,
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
    })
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
