//! "Reuse it" (#3124): Claude replies with edits of a text and never with a new one, and this
//! applies them. Each edit is checked first, and one that fails is left out with its reason, so
//! every word that no edit names stays as it was. No call and no key is here.
use super::action::{Obj, num, sanitize, text as text_of, tuple};
use super::app::View;
use super::boxes::Boxes;
use super::envelope::esc;
use super::fill::Here;
use super::is_word;
use super::parse::{self, Change};
use super::redact::{self, HIDDEN};
use super::template::{Form, Owner, Row, SLOTS, at, place_name, slot, template_name};
use serde_json::{Value, json};
use std::ops::Range;

/// The most places Claude makes. Those for [`HIDDEN`] do not count.
const PLACES_MAX: usize = 5;
/// The most [`HIDDEN`]s of a text: a template marks each place with a character of its own.
const HIDDEN_MAX: usize = 90;

/// The reply of a plan nobody asked Claude for.
const NO_EDITS: &str = "<edits></edits>";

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
    /// What a place's answer starts with, which only a person gives.
    pub first: String,
    pub why: String,
    /// Off, the old words stay.
    pub on: bool,
    /// A person picked its words (#3164), so no reply of Claude's takes it away.
    pub mine: bool,
    /// Where the old words are, more than once only for a place.
    at: Vec<Range<usize>>,
    /// The words it names, without the blanks around them: where a person's own new words go.
    words: Range<usize>,
}

impl Edit {
    /// Where its words begin in the text.
    pub fn start(&self) -> usize {
        self.words.start
    }

    pub fn is_place(&self) -> bool {
        self.kind != Kind::Wording
    }

    fn has(&self, r: &Range<usize>) -> bool {
        self.at.iter().any(|o| meet(r, o))
    }

    /// The place of a person's own words, which are at `at` in `text`.
    fn picked(text: &str, at: Vec<Range<usize>>, name: String, question: String, first: String) -> Self {
        Self {
            kind: Kind::Place,
            old: text[at[0].clone()].into(),
            new: name,
            question,
            first,
            why: String::new(),
            on: true,
            mine: true,
            words: at[0].clone(),
            at,
        }
    }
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

/// The places in a text that a panel's state has.
fn ranges(v: Value) -> Result<Vec<Range<usize>>, String> {
    let Value::Array(all) = v else {
        return Err("a change with no words".into());
    };
    let one = |v| tuple(v).and_then(|[a, b]| Ok(num(a)?..num(b)?));
    all.into_iter().map(one).collect()
}

/// Whether `s` goes on after the end of a line or of a sentence. As a place it would take a rule of the
/// text with it, such as "Do not push.", and the answer to its question would not bring that back.
///
/// A sentence ends in a word with a letter or a digit and a mark, and the next word starts one: `./...` and
/// `.` are no ends, nor is `1.` at the start of a list's line, nor a mark before a small letter or a dash.
fn runs_on(s: &str) -> bool {
    let close = [')', ']', '"', '\'', '`', '*'];
    let ends = |w: &str| {
        let w = w.trim_end_matches(close);
        let word = w.trim_end_matches(['.', '!', '?', '…']);
        word.len() < w.len() && word.contains(char::is_alphanumeric)
    };
    let starts = |w: &str| w.starts_with(|c: char| c.is_alphanumeric() && !c.is_lowercase() || "\"'`([*".contains(c));
    let words: Vec<_> = s.split_whitespace().collect();
    let number = |w: &str| w.trim_end_matches('.').bytes().all(|b| b.is_ascii_digit());
    let list = usize::from(words.first().is_some_and(|w| number(w)));
    s.trim().contains('\n') || words[list..].windows(2).any(|w| ends(w[0]) && starts(w[1]))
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
                first: String::new(),
                why: "a secret is never saved".into(),
                on: true,
                mine: false,
                words: h.clone(),
                at: vec![h],
            });
        }
        for c in all {
            match p.check(&c, here) {
                Ok(e) => p.edits.push(e),
                Err(why) => p.left.push((c.old, why.into())),
            }
        }
        if !p.fits() {
            return Err("the changes do not fit your text, so nothing was changed");
        }
        // as the screen lists them: the places, then the wording, each as the text has them
        p.sort();
        Ok(p)
    }

    fn sort(&mut self) {
        self.edits.sort_by_key(|e| (e.kind == Kind::Wording, e.words.start, e.mine));
    }

    /// Puts a person's own places `mine` in beside Claude's edits. Words are in one edit only, so where
    /// `mine` has them Claude's place leaves them, or comes in as taken back when no other are left.
    fn beside(&mut self, mine: Vec<Edit>) {
        let theirs = self.edits.len();
        self.edits.extend(mine);
        for i in 0..theirs {
            let free = |r: &&Range<usize>| !self.edits[theirs..].iter().any(|o| o.on && o.has(r));
            let at: Vec<_> = self.edits[i].at.iter().filter(free).cloned().collect();
            if at.is_empty() || !self.edits[i].is_place() && at != self.edits[i].at {
                self.edits[i].on = false;
                continue;
            }
            self.edits[i].at = at;
            if self.clash(i).is_some() {
                self.edits[i].new = self.free(&self.edits[i].new);
            }
        }
        self.sort();
    }

    /// The edit that is on and has words of the edit `i`, or its name: only one of them can be on.
    pub fn clash(&self, i: usize) -> Option<&Edit> {
        let e = &self.edits[i];
        let same = |o: &Edit| e.is_place() && o.is_place() && o.new == e.new || e.at.iter().any(|r| o.has(r));
        let mut others = self.edits.iter().enumerate().filter(|(j, o)| *j != i && o.on);
        others.find(|(_, o)| same(o)).map(|(_, o)| o)
    }

    /// Where the words at `r` become a place when a person picks them: there, and wherever else they
    /// stand and no edit that is on has them.
    pub fn picks(&self, r: &Range<usize>) -> Vec<Range<usize>> {
        let mut at = found(&self.text, &self.text[r.clone()]);
        if !at.contains(r) {
            at = vec![r.clone()];
        }
        at.retain(|a| !self.edits.iter().any(|e| e.on && e.has(a)));
        at
    }

    /// Makes the words at `r` a place, and gives which edit that is.
    fn pick(&mut self, r: &Range<usize>, here: &Here) -> Result<usize, String> {
        let at = self.picks(r);
        if self.edits.iter().filter(|e| e.is_place()).count() >= SLOTS.count() {
            return Err(format!("a template has at most {} places", SLOTS.count()));
        }
        let words = &self.text[r.clone()];
        let own = here.all().into_iter().find(|(_, v)| !v.is_empty() && *v == words);
        let e = match own {
            Some((k, _)) => Edit::picked(&self.text, at, self.free(k), format!("Which {k}?"), String::new()),
            None => {
                let first = words.split_whitespace().collect::<Vec<_>>().join(" ");
                Edit::picked(&self.text, at, self.free("value"), "Which one?".into(), first)
            }
        };
        self.edits.push(e);
        self.sort();
        let there = |e: &Edit| e.on && e.at.contains(r);
        Ok(self.edits.iter().position(there).unwrap_or(0))
    }

    /// Whether the text is the same again with the old words of every edit that is on.
    fn fits(&self) -> bool {
        self.build(|e| e.old.clone()) == self.text
    }

    /// `name`, or with a number when a place that is on has it.
    fn free(&self, name: &str) -> String {
        let taken = |n: &str| self.edits.iter().any(|e| e.on && e.is_place() && e.new == n);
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
        at.retain(|r| !self.edits.iter().any(|e| e.has(r)));
        if at.is_empty() {
            return Err("another change has the same words");
        }
        let from = at[0].start + c.old.len() - c.old.trim_start().len();
        let words = from..from + c.old.trim().len();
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
            first: String::new(),
            why: c.why.replace('\n', " "),
            on: true,
            mine: false,
            at,
            words,
        })
    }

    /// What a person made of the edit `i`: a place's name, question and first answer, or the new words
    /// alone. `Err` leaves it as it was.
    pub fn correct(&mut self, i: usize, new: &str, question: &str, first: &str) -> Result<(), String> {
        let new = self.put(i, new, question, first)?;
        let other = |(j, e): (usize, &Edit)| j != i && e.on && e.is_place() && e.new == new.edits[i].new;
        if new.edits[i].kind != Kind::Wording && self.edits.iter().enumerate().any(other) {
            return Err(format!("{} is the name of another place", spaced(&new.edits[i].new)));
        }
        *self = new;
        Ok(())
    }

    /// This plan with the edit `i` so. It does not look for another place of that name.
    fn put(&self, i: usize, new: &str, question: &str, first: &str) -> Result<Self, String> {
        let mut p = self.clone();
        let e = p.edits.get_mut(i).ok_or("a change that is not there")?;
        if (e.new.as_str(), e.question.as_str(), e.first.as_str()) == (new, question, first) {
            return Ok(p);
        }
        if [new, question, first].iter().any(|s| slot(s)) {
            return Err("that has a character that marks a place".into());
        }
        if e.kind == Kind::Wording {
            // its question, if Claude gave one, is never shown
            e.new = new.into();
            e.at = vec![if new.is_empty() {
                gap(&self.text, &e.words)
            } else {
                e.words.clone()
            }];
            e.old = self.text[e.at[0].clone()].into();
        } else {
            let name = new.replace([' ', '-'], "_");
            place_name(&name).map_err(|_| "a name is letters, digits and blanks, and starts with a letter")?;
            if question.is_empty() {
                return Err("a place needs a question".into());
            }
            (e.new, e.question, e.first) = (name, question.into(), first.into());
        }
        if !p.fits() {
            return Err("another change has the same words".into());
        }
        Ok(p)
    }

    /// The text in pieces, with the edits that are on.
    fn parts(&self) -> Vec<Part<'_>> {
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

    /// [`Plan::parts`] with the edits that are on, and where in the text each begins.
    pub fn pieces(&self) -> Vec<(usize, Part<'_>)> {
        let mut from = 0;
        let one = |p: Part<'_>| match p {
            Part::Kept(t) => t.len(),
            Part::New(e) => e.at[0].len(),
        };
        let mut all = vec![];
        for p in self.parts() {
            all.push((from, p));
            from += one(p);
        }
        all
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
            _ => format!("{}{}{}", marks[0], spaced(&e.new), marks[1]),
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
                default: e.first.clone(),
                slot: true,
            })
            .collect();
        let text = self.build(|e| match e.kind {
            Kind::Wording => e.new.clone(),
            _ => rows.iter().find(|r| r.name == e.new).map_or(String::new(), |r| r.value.clone()),
        });
        Form::reused(text, rows)
    }

    /// Whether Claude has a change in it. The places of secrets are the panel's own.
    fn found(&self) -> bool {
        self.edits.iter().any(|e| e.kind != Kind::Hidden && !e.mine)
    }

    /// Takes the edit `i` back or puts it in again. `Err` says why not.
    pub fn flip(&mut self, i: usize) -> Result<(), String> {
        let Some(e) = self.edits.get(i) else { return Ok(()) };
        if e.kind == Kind::Hidden {
            return Err("a secret is never saved, so its place stays".into());
        }
        if !e.on
            && let Some(o) = self.clash(i)
        {
            let what = if o.is_place() {
                format!("the place {}", spaced(&o.new))
            } else {
                "another change".into()
            };
            let has = if e.at.iter().any(|r| o.has(r)) {
                "these words"
            } else {
                "this name"
            };
            return Err(format!("{what} has {has} now: take that back first"));
        }
        self.edits[i].on ^= true;
        Ok(())
    }
}

/// A place's name as a person reads it.
pub fn spaced(name: &str) -> String {
    name.replace('_', " ")
}

/// A change that is open in its boxes.
#[derive(Clone)]
pub struct Open {
    pub at: usize,
    pub boxes: Boxes,
    /// Its words were just picked: it goes again when it is not kept.
    pub fresh: bool,
}

/// "Reuse it" from the button to the saved template.
#[derive(Clone)]
pub struct Reuse {
    /// As [`shown`] gives it.
    pub text: String,
    here: Here,
    /// The view its button was on.
    pub back: View,
    /// The history holds the text.
    pub kept: bool,
    /// The call is out.
    pub asking: bool,
    /// Claude's reply, none when only a person made changes, and what it became.
    pub done: Option<(Option<String>, Plan)>,
    /// The change that is open.
    pub one: Option<Open>,
    /// The template's name, what it is for and, in words, whom.
    pub name: Boxes,
    pub owner: Owner,
}

impl Reuse {
    pub fn new(text: &str, here: Here, back: View, kept: bool) -> Self {
        let clean = |s: &str| sanitize(s);
        Self {
            text: shown(text),
            here: Here {
                folder: clean(&here.folder),
                project: clean(&here.project),
                branch: clean(&here.branch),
            },
            back,
            kept,
            asking: true,
            done: None,
            one: None,
            name: Boxes::new(&[
                ("Name", "letters, digits and dashes", ""),
                ("What for", "one line, for you", ""),
                ("For", "", &Owner::Every.whom()),
            ]),
            owner: Owner::Every,
        }
    }

    /// The text is the saved template `f`, whose name and the rest are proposed for the new one (#3164).
    pub fn of(mut self, f: &Form) -> Self {
        let named = [f.name.as_str(), f.about.as_str(), &f.owner.whom()];
        self.name = Boxes::new(&[
            ("Name", self.name.all[0].hint, named[0]),
            ("What for", self.name.all[1].hint, named[1]),
            ("For", "", named[2]),
        ]);
        self.owner = f.owner.clone();
        self
    }

    pub fn sent(&self) -> String {
        sent(&self.text, &self.here)
    }

    /// Takes the reply. After an `Err` the changes of an earlier reply are still there, also when this
    /// one has none.
    pub fn take(&mut self, out: String) -> Result<(), &'static str> {
        let mut plan = Plan::new(self.text.clone(), &self.here, &out)?;
        if !plan.found() && self.plan().is_some_and(Plan::found) {
            return Err("Claude found nothing that fits this time, so the changes you had are still here");
        }
        if let Some(p) = self.plan() {
            plan.beside(p.edits.iter().filter(|e| e.mine).cloned().collect());
        }
        self.done = Some((Some(out), plan));
        Ok(())
    }

    /// Starts with no change and no call, for places made by hand.
    pub fn by_hand(mut self) -> Result<Self, &'static str> {
        self.asking = false;
        self.done = Some((None, Plan::new(self.text.clone(), &self.here, NO_EDITS)?));
        Ok(self)
    }

    /// Claude was asked, so there is something that was paid for.
    pub fn asked(&self) -> bool {
        self.done.as_ref().is_some_and(|(reply, _)| reply.is_some())
    }

    /// Makes the words at `r` a place and opens it.
    pub fn pick(&mut self, r: &Range<usize>) -> Result<(), String> {
        let Some((_, plan)) = &mut self.done else { return Ok(()) };
        let at = plan.pick(r, &self.here)?;
        let e = &plan.edits[at];
        // the panel fills one of its own names; any other is the person's to give
        let name = if e.first.is_empty() { spaced(&e.new) } else { String::new() };
        let boxes = Boxes::new(&[
            ("Place", "a name, such as page", &name),
            ("Question", "", &e.question),
            ("Starts with", "empty", &e.first),
        ]);
        self.one = Some(Open { at, boxes, fresh: true });
        Ok(())
    }

    pub fn plan(&self) -> Option<&Plan> {
        self.done.as_ref().map(|(_, p)| p)
    }

    /// Opens the change `i` in its boxes. False when there is none.
    pub fn open(&mut self, i: usize) -> bool {
        let Some(e) = self.plan().and_then(|p| p.edits.get(i)) else {
            return false;
        };
        let boxes = match e.kind {
            Kind::Wording => Boxes::new(&[("New words", "none, the words go", &e.new)]),
            _ => Boxes::new(&[
                ("Place", "", &spaced(&e.new)),
                ("Question", "", &e.question),
                ("Starts with", "empty", &e.first),
            ]),
        };
        self.one = Some(Open {
            at: i,
            boxes,
            fresh: false,
        });
        true
    }

    /// The change that is open.
    pub fn edit(&self) -> Option<&Edit> {
        self.plan()?.edits.get(self.one.as_ref()?.at)
    }

    /// Closes the open change and puts it in the text as its boxes have it, or with `keep` false takes it
    /// back. After an `Err` it is still open.
    pub fn close(&mut self, keep: bool) -> Result<(), String> {
        let (Some(Open { at, boxes: b, fresh }), Some((_, plan))) = (&self.one, &mut self.done) else {
            return Ok(());
        };
        // as a whole or not at all, as it stays open after an `Err`
        let mut new = plan.clone();
        if keep && (b.touched() || *fresh) {
            new.correct(*at, b.text(0), b.text(1), b.text(2))?;
        }
        if *fresh && !keep {
            new.edits.remove(*at);
        } else if new.edits[*at].on != keep {
            new.flip(*at)?;
        }
        *plan = new;
        self.one = None;
        Ok(())
    }

    /// The template's name as it was typed, its blanks as dashes. `Err` says why it is none. The name
    /// leaves its box only through here.
    pub fn named(&self) -> Result<String, String> {
        let name = sanitize(self.name.text(0)).replace([' ', '_'], "-");
        template_name(&name).map(|()| name)
    }

    /// The template it makes, with what was typed about it. A name that is refused stays in its box.
    pub fn form(&self) -> Option<Form> {
        let mut f = self.plan()?.form();
        f.name = self.named().unwrap_or_default();
        f.about = sanitize(self.name.text(1));
        f.owner = self.owner.clone();
        Some(f)
    }

    /// It for a person to read, with what is typed in a change that is open.
    pub fn plain(&self) -> String {
        let form = self.form().map(|f| f.plain()).unwrap_or_default();
        let open = self.one.iter().filter(|o| o.boxes.touched()).flat_map(|o| &o.boxes.all);
        let open: String = open.map(|l| format!("\nnot kept yet, {}: {}", l.label, l.text)).collect();
        let refused = match self.name.text(0) {
            name if !name.is_empty() && self.named().is_err() => format!("\nnot kept yet, Name: {name}"),
            _ => String::new(),
        };
        form + &open + &refused
    }

    /// There are changes in it, or the panel's place for a secret.
    pub fn changes(&self) -> bool {
        self.plan().is_some_and(|p| !p.edits.is_empty())
    }

    /// Leaving it would lose something: changes that were paid for, or what was typed on any of its screens.
    pub fn unsaved(&self) -> bool {
        let made = |p: &Plan| p.edits.iter().any(|e| self.asked() || e.mine);
        self.plan().is_some_and(made) || self.name.touched() || self.one.as_ref().is_some_and(|o| o.boxes.touched())
    }

    /// For a hidden panel's state, with `back` as its writer gives it. [`Reuse::restore`] reads it.
    pub fn state(&self, back: Value) -> Option<Value> {
        let (reply, plan) = self.done.as_ref()?;
        let ends = |e: &Edit| e.at.iter().map(|r| [r.start, r.end]).collect::<Vec<_>>();
        let edit = |e: &Edit| json!([e.on, e.new, e.question, e.first, ends(e)]);
        let edits: Vec<_> = plan.edits.iter().map(edit).collect();
        let one = self.one.as_ref().map(|o| json!([o.at, o.boxes.state(), o.fresh]));
        let mine: Vec<_> = plan.edits.iter().filter(|e| e.mine).map(ends).collect();
        let Here { folder, project, branch } = &self.here;
        Some(json!({
            "text": self.text, "folder": folder, "project": project, "branch": branch, "back": back, "kept": self.kept, "reply": reply,
            "mine": mine, "edits": edits, "one": one, "name": self.name.state(), "for": self.owner.state(),
        }))
    }

    /// A person's own place read back from where its words are.
    fn mine(&self, v: Value) -> Result<Edit, String> {
        let at = ranges(v)?;
        let taken: Vec<_> = self.text.match_indices(HIDDEN).map(|(i, h)| i..i + h.len()).collect();
        let words = at.first().and_then(|r| self.text.get(r.clone())).filter(|w| !w.trim().is_empty());
        let fits = |i: usize| {
            let r = &at[i];
            self.text.get(r.clone()) == words && !taken.iter().any(|t| meet(r, t)) && (i == 0 || at[i - 1].end <= r.start)
        };
        if words.is_none() || !(0..at.len()).all(fits) {
            return Err("a place whose words are not in the text".into());
        }
        Ok(Edit::picked(&self.text, at, String::new(), String::new(), String::new()))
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
        let mut r = Self::new(&text, here, back, o.flag("kept")?);
        r.asking = false;
        let mut mine = vec![];
        for v in o.list("mine")? {
            mine.push(r.mine(v)?);
        }
        let reply = match o.take("reply")? {
            Value::Null => None,
            v => Some(text_of(v)?),
        };
        let mut plan = Plan::new(r.text.clone(), &r.here, reply.as_deref().unwrap_or(NO_EDITS))?;
        plan.edits.extend(mine);
        plan.sort();
        let edits = o.list("edits")?;
        if edits.len() != plan.edits.len() {
            return Err("changes that are not the reply's".into());
        }
        // one may have words or a name that another had before, so that is looked at when all are there
        let mut typed = vec![];
        for (e, v) in plan.edits.iter_mut().zip(edits) {
            let [on, new, question, first, at] = tuple(v)?;
            let at = ranges(at)?;
            // Claude's place may have left words to a person's own
            if e.kind == Kind::Place && !e.mine {
                e.at.retain(|r| at.contains(r));
            }
            e.on = on.as_bool().ok_or("a bad mark on a change")?;
            typed.push(([new, question, first].map(|v| text_of(v).map(|s| sanitize(&s))), at));
        }
        for (i, ([new, question, first], at)) in typed.into_iter().enumerate() {
            plan = plan.put(i, &new?, &question?, &first?)?;
            let e = &plan.edits[i];
            if e.at != at || at.is_empty() || e.kind == Kind::Hidden && !e.on || e.new.is_empty() && e.is_place() {
                return Err("a change that is not as it was made".into());
            }
        }
        if (0..plan.edits.len()).any(|i| plan.edits[i].on && plan.clash(i).is_some()) {
            return Err("two changes of the same words or one name".into());
        }
        r.done = Some((reply, plan));
        if let v @ Value::Array(_) = o.take("one")? {
            let [i, boxes, fresh] = tuple(v)?;
            if !r.open(num(i)?) {
                return Err("a change that is not there".into());
            }
            let fresh = fresh.as_bool().ok_or("a bad mark on a change")?;
            let one = r.one.as_mut().ok_or("a change that is not there")?;
            one.boxes.restore(boxes)?;
            one.fresh = fresh && r.done.as_ref().is_some_and(|(_, p)| p.edits[one.at].mine);
        }
        r.name.restore(o.take("name")?)?;
        r.owner = Owner::restore(o.take("for")?)?;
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
        // words of one's own go where the old ones were, and none take their blank along
        let gone = p.edits.iter().position(|e| e.old.starts_with("It fails")).unwrap();
        p.correct(gone, "It works.", "", "").unwrap();
        assert!(p.marked(["<<", ">>"]).contains("<<secret>>\n\nIt works.\n\nקוד"));
        p.correct(gone, "", "", "").unwrap();
        assert_eq!(p.marked(["<<", ">>"]), new);
        p.edits.iter_mut().for_each(|e| e.on = false);
        assert_eq!(p.marked(["<<", ">>"]), shown(text));
        assert!(Plan::new(shown(text), &here, out.strip_suffix("</edits>").unwrap()).is_err());
    }
}
