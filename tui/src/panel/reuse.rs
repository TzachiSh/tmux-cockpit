//! "Reuse it" (#3124): Claude replies with edits of a text and never with a new one, and this
//! applies them. Each edit is checked first, and one that fails is left out with its reason, so
//! every word that no edit names stays as it was. No call and no key is here.
use super::action::{Obj, num, sanitize};
use super::app::View;
use super::envelope::esc;
use super::fill::Here;
use super::is_word;
use super::parse::{self, Change};
use super::redact::{self, HIDDEN};
use super::template::{Form, Row, SLOTS, at, place_name, slot};
use serde_json::{Value, json};
use std::ops::Range;

/// The most places Claude makes. Those for [`HIDDEN`] do not count.
const PLACES_MAX: usize = 5;
/// The most [`HIDDEN`]s of a text: a template marks each place with a character of its own.
const HIDDEN_MAX: usize = 90;

/// The most text that is sent.
pub const SENT_MAX: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Place,
    /// The panel's own place for a secret that is not there any more.
    Hidden,
    /// Other words, or none: only a person can tell whether they are right.
    Wording,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub kind: Kind,
    pub old: String,
    /// A place's name, or the new words.
    pub new: String,
    pub question: String,
    pub why: String,
    /// Off, the old words stay.
    pub on: bool,
    /// Where the old words are, more than once only for a place.
    at: Vec<Range<usize>>,
}

/// A piece of the text: as it was, or what an edit put there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part<'a> {
    Kept(&'a str),
    New(&'a Edit),
}

/// A text and its edits.
#[derive(Clone, Debug)]
pub struct Plan {
    text: String,
    pub edits: Vec<Edit>,
    /// The old words of each edit that was left out, and why.
    pub left: Vec<(String, String)>,
}

/// `text` as it goes out and as the template starts from it: a template never holds a secret.
pub fn shown(text: &str) -> String {
    redact::redact_clean(&sanitize(text)).0
}

/// How many secrets [`shown`] hides in `text`.
pub fn hidden(text: &str) -> usize {
    redact::redact_clean(&sanitize(text)).1
}

/// What the call sends, `text` being [`shown`].
pub fn sent(text: &str, here: &Here) -> String {
    let own = here.all().map(|(k, v)| format!("<{k}>{}</{k}>\n", esc(&shown(v)))).concat();
    format!("{own}<prompt>\n{}\n</prompt>", esc(text))
}

/// Where `v` is in `text`, whole words only.
fn found(text: &str, v: &str) -> Vec<Range<usize>> {
    let all = text.match_indices(v).map(|(i, _)| i);
    all.filter(|i| at(text, *i, v) || prefixed(&text[..*i]) && at(&text[*i..], 0, v))
        .map(|i| i..i + v.len())
        .collect()
}

/// Whether `before` ends in Hebrew's one-letter words, which are written onto the next word, with a
/// dash before a Latin one.
fn prefixed(before: &str) -> bool {
    let word = before.strip_suffix('-').unwrap_or(before);
    let start = word.trim_end_matches(['ו', 'ב', 'כ', 'ל', 'מ', 'ש', 'ה']);
    start.len() < word.len() && !start.ends_with(is_word)
}

/// Whether `s` goes on after the end of a line or of a sentence. As a place it would take a rule of the
/// text with it, such as "Do not push.", and the answer to its question would not bring that back.
fn runs_on(s: &str) -> bool {
    let ends = |w: &str| w.trim_end_matches([')', ']', '"', '\'', '`', '*']).ends_with(['.', '!', '?', '…']);
    let mut words = s.split_whitespace().rev();
    words.next();
    s.trim().contains('\n') || words.any(ends)
}

fn meet(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// `r` with the blank or the line ends that would be left double once its words are gone.
fn gap(text: &str, r: &Range<usize>) -> Range<usize> {
    let (before, after) = (&text[..r.start], &text[r.end..]);
    if before.is_empty() || before.ends_with('\n') {
        let blank = after.len() - after.trim_start_matches('\n').len();
        let most = if before.is_empty() || before.ends_with("\n\n") { 2 } else { 1 };
        return r.start..r.end + blank.min(most);
    }
    let spare = before.ends_with(' ') && after.chars().next().is_none_or(char::is_whitespace);
    r.start - usize::from(spare)..r.end
}

impl Plan {
    /// The edits of the reply `out` on `text`, which is [`shown`]. `Err` says why there are none.
    pub fn new(text: String, here: &Here, out: &str) -> Result<Self, &'static str> {
        let Some(all) = parse::changes(out) else {
            return Err("Claude's answer was cut off or cannot be read, so nothing was changed");
        };
        let hidden: Vec<_> = text.match_indices(HIDDEN).map(|(i, h)| i..i + h.len()).collect();
        if hidden.len() > HIDDEN_MAX || slot(&text) {
            return Err("this text cannot become a template: it has too many hidden secrets or an odd character");
        }
        let mut p = Self {
            text,
            edits: vec![],
            left: vec![],
        };
        for h in hidden {
            let name = p.free("secret");
            p.edits.push(Edit {
                kind: Kind::Hidden,
                old: HIDDEN.into(),
                new: name,
                question: "What goes here? It was hidden as a secret.".into(),
                why: "a secret is never saved".into(),
                on: true,
                at: vec![h],
            });
        }
        for c in all {
            match p.check(&c, here) {
                Ok(e) => p.edits.push(e),
                Err(why) => p.left.push((c.old, why.into())),
            }
        }
        if p.build(|e| e.old.clone()) != p.text {
            return Err("the changes do not fit your text, so nothing was changed");
        }
        // as the screen lists them: the places, then the wording, each as the text has them
        p.edits.sort_by_key(|e| (e.kind == Kind::Wording, e.at[0].start));
        Ok(p)
    }

    /// `name`, or with a number when a place has it.
    fn free(&self, name: &str) -> String {
        let taken = |n: &str| self.edits.iter().any(|e| e.kind != Kind::Wording && e.new == n);
        let mut all = std::iter::once(name.to_string()).chain((2..).map(|i| format!("{name}_{i}")));
        all.find(|n| !taken(n)).unwrap_or_default()
    }

    fn check(&self, c: &Change, here: &Here) -> Result<Edit, &'static str> {
        if c.old.is_empty() {
            return Err("it names no words of the text");
        }
        if [&c.old, &c.new, &c.question]
            .iter()
            .any(|s| s.contains(HIDDEN) || slot(s) || !redact::kinds(s).is_empty())
        {
            return Err("it holds a secret or an odd character");
        }
        let mut at = found(&self.text, &c.old);
        if at.is_empty() {
            return Err("its words are not in the text");
        }
        if !c.place && at.len() > 1 {
            return Err("its words are there more than once, so it is not clear which are meant");
        }
        at.retain(|r| !self.edits.iter().flat_map(|e| &e.at).any(|o| meet(r, o)));
        if at.is_empty() {
            return Err("another change has the same words");
        }
        if !c.place {
            if c.new == c.old {
                return Err("it changes nothing");
            }
            if c.new.is_empty() {
                at[0] = gap(&self.text, &at[0]);
            }
        } else if c.question.is_empty() {
            return Err("it has no question to ask");
        } else if runs_on(&c.old) {
            return Err("it goes on past the end of a sentence or a line");
        } else if place_name(&c.new).is_err() {
            return Err("its name cannot be used");
        } else if self.edits.iter().filter(|e| e.kind == Kind::Place).count() >= PLACES_MAX {
            return Err("there are five places already");
        }
        // the panel fills these, so the value decides about the name and not Claude
        let own = here.all().into_iter().find(|(_, v)| !v.is_empty() && *v == c.old);
        let name = own.map_or(c.new.as_str(), |(k, _)| k);
        let stolen = own.is_none() && here.all().iter().any(|(k, _)| *k == name);
        let new = match c.place {
            true if stolen => self.free(&format!("other_{name}")),
            true => self.free(name),
            false => c.new.clone(),
        };
        Ok(Edit {
            kind: if c.place { Kind::Place } else { Kind::Wording },
            old: match at.as_slice() {
                [one] => self.text[one.clone()].into(),
                _ => c.old.clone(),
            },
            new,
            question: c.question.replace('\n', " "),
            why: c.why.replace('\n', " "),
            on: true,
            at,
        })
    }

    /// The text in pieces, with the edits that are on.
    pub fn parts(&self) -> Vec<Part<'_>> {
        let mut all: Vec<_> = self
            .edits
            .iter()
            .filter(|e| e.on)
            .flat_map(|e| e.at.iter().map(move |r| (r, e)))
            .collect();
        all.sort_by_key(|(r, _)| r.start);
        let (mut out, mut from) = (vec![], 0);
        for (r, e) in all {
            if from < r.start {
                out.push(Part::Kept(&self.text[from..r.start]));
            }
            out.push(Part::New(e));
            from = r.end;
        }
        if from < self.text.len() {
            out.push(Part::Kept(&self.text[from..]));
        }
        out
    }

    /// The text with `f` for each edit that is on.
    fn build(&self, f: impl Fn(&Edit) -> String) -> String {
        let one = |p: Part| match p {
            Part::Kept(t) => t.to_string(),
            Part::New(e) => f(e),
        };
        self.parts().into_iter().map(one).collect()
    }

    /// The new text, each place between `marks`.
    pub fn marked(&self, marks: [&str; 2]) -> String {
        self.build(|e| match e.kind {
            Kind::Wording => e.new.clone(),
            _ => format!("{}{}{}", marks[0], e.new.replace('_', " "), marks[1]),
        })
    }

    /// The form that names and saves it.
    pub fn form(&self) -> Form {
        let places = self.edits.iter().filter(|e| e.on && e.kind != Kind::Wording);
        let rows: Vec<Row> = places
            .zip(SLOTS)
            .map(|(e, c)| Row {
                on: true,
                name: e.new.clone(),
                question: e.question.clone(),
                value: c.into(),
                default: String::new(),
                slot: true,
            })
            .collect();
        let text = self.build(|e| match e.kind {
            Kind::Wording => e.new.clone(),
            _ => rows.iter().find(|r| r.name == e.new).map_or(String::new(), |r| r.value.clone()),
        });
        Form::reused(text, rows)
    }

    /// Takes the edit `i` back or puts it in again. `Err` says why not.
    pub fn flip(&mut self, i: usize) -> Result<(), &'static str> {
        match self.edits.get_mut(i) {
            Some(e) if e.kind == Kind::Hidden => Err("a secret is never saved, so its place stays"),
            Some(e) => {
                e.on ^= true;
                Ok(())
            }
            None => Ok(()),
        }
    }
}

/// "Reuse it" from the button to the saved template.
#[derive(Clone)]
pub struct Reuse {
    /// As [`shown`] gives it.
    pub text: String,
    here: Here,
    /// The view its button was on.
    pub back: View,
    /// The call is out.
    pub asking: bool,
    /// Claude's reply, and what it became.
    pub done: Option<(String, Plan)>,
}

impl Reuse {
    pub fn new(text: &str, here: Here, back: View) -> Self {
        let clean = |s: &str| sanitize(s);
        Self {
            text: shown(text),
            here: Here {
                folder: clean(&here.folder),
                project: clean(&here.project),
                branch: clean(&here.branch),
            },
            back,
            asking: true,
            done: None,
        }
    }

    pub fn sent(&self) -> String {
        sent(&self.text, &self.here)
    }

    /// Takes the reply. After an `Err` the changes of an earlier reply are still there.
    pub fn take(&mut self, out: String) -> Result<(), &'static str> {
        let plan = Plan::new(self.text.clone(), &self.here, &out)?;
        self.done = Some((out, plan));
        Ok(())
    }

    pub fn plan(&self) -> Option<&Plan> {
        self.done.as_ref().map(|(_, p)| p)
    }

    /// Something was paid for that is not saved.
    pub fn unsaved(&self) -> bool {
        self.plan().is_some_and(|p| !p.edits.is_empty())
    }

    /// For a hidden panel's state, with `back` as its writer gives it. [`Reuse::restore`] reads it.
    pub fn state(&self, back: Value) -> Option<Value> {
        let (reply, plan) = self.done.as_ref()?;
        let off: Vec<usize> = (0..plan.edits.len()).filter(|i| !plan.edits[*i].on).collect();
        let Here { folder, project, branch } = &self.here;
        Some(json!({"text": self.text, "folder": folder, "project": project, "branch": branch, "back": back, "reply": reply, "off": off}))
    }

    /// The reply is checked again as when it came, so no odd state gets an edit past the checks.
    pub fn restore(v: Value, view: impl Fn(Value) -> Result<View, String>) -> Result<Self, String> {
        let mut o = Obj::of(v)?;
        let here = Here {
            folder: o.text("folder")?,
            project: o.text("project")?,
            branch: o.text("branch")?,
        };
        let (text, back) = (o.text("text")?, view(o.take("back")?)?);
        if !matches!(back, View::Result { .. }) {
            return Err("a text from no result".into());
        }
        let mut r = Self::new(&text, here, back);
        r.asking = false;
        r.take(o.text("reply")?)?;
        for i in o.list("off")? {
            let i = num(i)?;
            let plan = r.done.as_mut().map(|(_, p)| p).filter(|p| i < p.edits.len());
            plan.ok_or("a change that is not there")?.flip(i)?;
        }
        o.done()?;
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(kind: &str, old: &str, new: &str) -> String {
        format!("<edit kind=\"{kind}\"><old>{old}</old><new>{new}</new><question>Which?</question><why>w</why></edit>")
    }

    /// #3124: only the words an edit names change, a bad edit is left out alone with its reason,
    /// and with an edit taken out its words are back.
    #[test]
    fn make_reusable_changes_only_the_words_an_edit_names() {
        let text = "In /r/shop run make check. The key is token=ghp_abcdefghijklmnopqrstuvwxyz0123456789.\n\nIt fails today.\n\nקוד: ב-/r/shop, on pay-v2. Do not push. Do not push.";
        let here = Here {
            folder: "/r/shop".into(),
            project: "shop".into(),
            branch: "pay-v2".into(),
        };
        let all = [
            edit("place", "/r/shop", "dir"),
            edit("place", "make check", "branch"),
            edit("wording", "It fails today.", ""),
            edit("place", "check. The", "x"),
            edit("wording", "Do not push.", "Push."),
            edit("place", "not there", "y"),
            edit("wording", "[hidden]", "z"),
            edit("place", "pay-v2", "b").replace("Which?", ""),
            edit("place", "push. Do not", "z"),
        ];
        let out = format!("<edits>\n{}\n</edits>", all.join("\n"));
        let mut p = Plan::new(shown(text), &here, &out).unwrap();
        let new =
            "In <<folder>> run <<other branch>>. The key is token=<<secret>>\n\nקוד: ב-<<folder>>, on pay-v2. Do not push. Do not push.";
        assert_eq!(p.marked(["<<", ">>"]), new);
        let left: Vec<_> = p
            .left
            .iter()
            .map(|(old, why)| (old.as_str(), why.split(',').next().unwrap()))
            .collect();
        let want = [
            ("check. The", "another change has the same words"),
            ("Do not push.", "its words are there more than once"),
            ("not there", "its words are not in the text"),
            ("[hidden]", "it holds a secret or an odd character"),
            ("pay-v2", "it has no question to ask"),
            ("push. Do not", "it goes on past the end of a sentence or a line"),
        ];
        assert_eq!(left, want);
        p.edits.iter_mut().for_each(|e| e.on = false);
        assert_eq!(p.marked(["<<", ">>"]), shown(text));
        assert!(Plan::new(shown(text), &here, out.strip_suffix("</edits>").unwrap()).is_err());
    }
}
