//! The overlap check (#710): does an edited prompt line paraphrase a held-out
//! case? N-gram checks miss a paraphrase, so a judge model answers yes or no
//! to [`QUESTION`], through [`super::judge::YES_NO_SCHEMA`], for each changed
//! line and each `holdout: yes` case, reading the case's text sections
//! ([`case`]). The rig prints a flagged pair's case
//! id and prompt line, never the case's text, so whoever edits the prompt
//! stays blind to the held-out cases. Verdicts are cached by (line hash, case
//! hash, model, question hash).
//!
//! Beside the judge, with no model call, [`copies`] finds a line that copies a
//! distinctive span of a case's text (#1798): what an n-gram check does catch.

use super::fnv;
use super::judge::System;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};

/// The first part of the judge's system prompt ([`system`]), its whole rubric.
/// Written in general words, from no held-out case.
pub const QUESTION: &str = "You check whether an edit to a system prompt leaks a case from a blind test set. \
You get one line of the prompt, in <prompt_line>, and one case from the blind set, in <case>: what the user \
saw and asked, each part in its own tag (<screen>, <repo>, <conversation>, <refs>, <agent>, <changes>, \
<request>), a part the case lacks left out. Answer yes only if the line restates this case's concrete \
situation: the same error or message, the same command, tool, file or value, or the same particular choice \
or answer the case turns on, so that a model which read the line would be primed for this case. A line that \
mirrors the case with other names or other wording counts. Answer no if the line describes a different \
situation, even one of the same kind (another failure and its cause, another finished edit), if it shares \
only the topic or kind of task, or if all it shares is the form of the question, such as why something \
stopped or undo that. Answer with one word: yes or no.";

/// The overlap judge's default model. With the case on stdin, haiku caught 2
/// and then 3 of 6 mirror lines on the same pairs, sonnet 6 of 6 in both runs.
/// With the case in a memfd system prompt, sonnet flagged the 6 mirrors in each
/// of three more runs, but the test-database leak line in about 1 run in 5 or fewer
/// (docs/contributing/panel-evals.md). The reply judges keep haiku: this one
/// grades no reply of sonnet's.
pub const DEFAULT_MODEL: &str = "sonnet";

/// What a verdict is filed under: the judge's system prompt with no case in
/// it, [`QUESTION`] and the case's frame, then its stdin with no line in it,
/// the line's frame. A reworded question or a new frame on either side
/// changes it, so the verdicts filed before are asked again.
pub fn framed_question() -> String {
    format!("{}{}", system(""), input(""))
}

/// The hash of [`framed_question`] and of the schema the judge answers
/// through: part of each cache key.
pub fn question_hash() -> String {
    super::judge::yes_no_hash(&framed_question())
}

/// `s` with each `</` escaped, so it cannot close the tag it sits in.
fn esc(s: &str) -> String {
    s.replace("</", "<\\/")
}

/// A case as the judge reads it: each section that holds text, as `<name>`,
/// its text escaped and `</name>`, in the order given. The cache keys a
/// verdict by this text's hash, so a change to any section asks again.
pub fn case(sections: &[(&str, &str)]) -> String {
    let held = sections.iter().filter(|(_, text)| !text.trim().is_empty());
    held.map(|(name, text)| format!("<{name}>\n{}\n</{name}>\n", esc(text))).collect()
}

/// The judge's system prompt for one case: [`QUESTION`], then a [`case`]'s
/// text, whose sections are escaped already. All of a case's calls send the
/// same one, so each after the first reads it from the prompt cache.
pub fn system(case: &str) -> String {
    format!("{QUESTION}\n<case>\n{case}</case>\n")
}

/// What the judge reads on stdin for one pair: the line alone, escaped.
pub fn input(line: &str) -> String {
    format!("<prompt_line>\n{}\n</prompt_line>\n", esc(line))
}

/// Pushes `l` trimmed, unless it is blank or already in `v`.
fn push_once(v: &mut Vec<String>, l: &str) {
    let l = l.trim();
    if !l.is_empty() && !v.iter().any(|x| x == l) {
        v.push(l.into());
    }
}

/// The lines a unified diff adds, trimmed, blanks dropped, each once. Only a
/// `+` line inside a hunk counts: a file's `+++` header comes before its first
/// `@@`.
pub fn added_lines(diff: &str) -> Vec<String> {
    let mut in_hunk = false;
    let mut v = vec![];
    for l in diff.lines() {
        if l.starts_with("diff ") {
            in_hunk = false
        } else if l.starts_with("@@") {
            in_hunk = true
        } else if let Some(added) = l.strip_prefix('+').filter(|_| in_hunk) {
            push_once(&mut v, added)
        }
    }
    v
}

/// The lines of `to` that `from` lacks, trimmed, blanks dropped, each once.
pub fn new_lines(from: &str, to: &str) -> Vec<String> {
    let old: Vec<&str> = from.lines().map(str::trim).collect();
    let mut v = vec![];
    for l in to.lines().filter(|l| !old.contains(&l.trim())) {
        push_once(&mut v, l)
    }
    v
}

/// A copied span (#1798): a run of this many tokens, in order, that a changed
/// line and a line of a held-out case share. Two of the 18 control lines hold
/// a generic run of 6 that a case may hold word for word ("user why won't it
/// work", "with 1 addition and 1 removal"), so it is at least 7, and 8 keeps a
/// token of margin.
pub const SPAN: usize = 8;

/// A copied span (#1798): this many tokens that a changed line and a held-out
/// case share, in any order. The control lines' words that no prompt file has
/// include generic pairs ({complaining, string}, {saved, blue}), so 2 could
/// flag by chance on a run whose known text is the prompt files alone.
pub const RARE: usize = 3;

/// The tokens of some text and its runs of [`SPAN`] tokens. A token is a word
/// ([`super::words`]) lowercased. Each line is read on its own, so a run never
/// crosses a line break.
#[derive(Default)]
pub struct Spans {
    words: HashSet<String>,
    runs: HashSet<String>,
}

impl Spans {
    pub fn of<'a>(texts: impl IntoIterator<Item = &'a str>) -> Spans {
        let mut s = Spans::default();
        for line in texts.into_iter().flat_map(str::lines) {
            let t: Vec<String> = super::words(line).map(str::to_lowercase).collect();
            s.runs.extend(t.windows(SPAN).map(|w| w.join(" ")));
            s.words.extend(t);
        }
        s
    }
}

/// What whoever edits the prompt may see, so a token or a run in it is no
/// sign of a copy: the `prompts` files' lines but the `changed` ones
/// ([`new_lines`]), as the working tree holds the edit, and the `tune` cases'
/// texts.
pub fn known(prompts: &[String], changed: &[String], tune: &[String]) -> Spans {
    let changed = changed.join("\n");
    let kept: Vec<String> = prompts.iter().flat_map(|p| new_lines(&changed, p)).collect();
    Spans::of(kept.iter().chain(tune).map(String::as_str))
}

/// Whether a changed `line` copies a held-out `case`'s text: they share a run
/// of [`SPAN`] tokens that `known` lacks, or [`RARE`] tokens that `known` lacks.
pub fn copies(line: &Spans, case: &Spans, known: &Spans) -> bool {
    let run = line.runs.iter().any(|r| case.runs.contains(r) && !known.runs.contains(r));
    let rare = line.words.iter().filter(|w| case.words.contains(*w) && !known.words.contains(*w));
    run || rare.count() >= RARE
}

/// A cache line's key: hashes of the line and the [`case`] text, the model,
/// and the question's hash. Never the text of a line or a case.
fn key(line: &str, case: &str, model: &str, question: &str) -> String {
    format!("{:016x}\t{:016x}\t{model}\t{question}", fnv(line), fnv(case))
}

/// Judge verdicts on disk: one `line hash TAB case hash TAB model TAB
/// question hash TAB yes|no` line each.
pub struct Cache {
    path: PathBuf,
    /// The hash of the question its verdicts answer: another question misses.
    question: String,
    map: HashMap<String, bool>,
}

impl Cache {
    /// The cache at `path` for the judge's `question`; a missing file is an
    /// empty cache.
    pub fn open(path: &Path, question: &str) -> Cache {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let map = text
            .lines()
            .filter_map(|l| l.rsplit_once('\t'))
            .filter_map(|(k, v)| super::judge::verdict_word(v).map(|v| (k.to_string(), v)))
            .collect();
        let question = super::judge::yes_no_hash(question);
        Cache {
            path: path.into(),
            question,
            map,
        }
    }

    pub fn get(&self, line: &str, case: &str, model: &str) -> Option<bool> {
        self.map.get(&key(line, case, model, &self.question)).copied()
    }

    /// Records a verdict, in memory and appended to the file.
    pub fn put(&mut self, line: &str, case: &str, model: &str, yes: bool) -> std::io::Result<()> {
        let k = key(line, case, model, &self.question);
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{k}\t{}", if yes { "yes" } else { "no" })?;
        self.map.insert(k, yes);
        Ok(())
    }
}

/// What a run of the judge gave: a verdict per pair (None for a failed call),
/// how many came from the cache, why each failed call failed, and the dollars.
#[derive(Debug, Default)]
pub struct Outcome {
    pub verdicts: Vec<Option<bool>>,
    pub cached: usize,
    pub failed: Vec<String>,
    pub usd: f64,
}

/// The verdict for each (line, case) pair, from the cache or one hermetic
/// call each, `jobs` cases at a time ([`ask_all`]); new verdicts go to the
/// cache.
pub fn judge_all(claude: &str, model: &str, pairs: &[(&str, &str)], jobs: usize, cache: &mut Cache) -> Outcome {
    let mut o = Outcome {
        verdicts: pairs.iter().map(|(l, r)| cache.get(l, r, model)).collect(),
        ..Outcome::default()
    };
    let todo: Vec<usize> = (0..pairs.len()).filter(|&i| o.verdicts[i].is_none()).collect();
    o.cached = pairs.len() - todo.len();
    if todo.is_empty() {
        return o;
    }
    for (&i, (v, usd)) in todo.iter().zip(ask_all(claude, model, pairs, &todo, jobs)) {
        o.usd += usd.unwrap_or(0.0);
        match v {
            Ok(yes) => {
                o.verdicts[i] = Some(yes);
                let _ = cache.put(pairs[i].0, pairs[i].1, model, yes);
            }
            Err(e) => o.failed.push(e),
        }
    }
    o
}

type Asked = (Result<bool, String>, Option<f64>);

/// One call for each pair in `todo`, case by case, `jobs` cases at a time, in
/// a scratch dir of the judge's own. A case's [`system`] prompt goes in a
/// memfd of its own, never on disk, and its calls run one after another: a
/// prompt cache entry serves only once the answer that wrote it has begun, so
/// each call after the case's first reads the case from the cache.
fn ask_all(claude: &str, model: &str, pairs: &[(&str, &str)], todo: &[usize], jobs: usize) -> Vec<Asked> {
    let root = match super::judge::Scratch::new() {
        Ok(r) => r,
        Err(e) => return todo.iter().map(|_| (Err(e.clone()), None)).collect(),
    };
    let groups = by_case(pairs, todo);
    let asked = super::judge::each(groups.len(), jobs, |g| {
        let cwd = root.0.join(format!("o{g}"));
        ask_case(claude, model, pairs, &groups[g], &cwd)
    });
    let mut got: HashMap<usize, Asked> = groups.iter().flatten().copied().zip(asked.into_iter().flatten()).collect();
    todo.iter().map(|i| got.remove(i).expect("each pair asked once")).collect()
}

/// `todo`'s pairs by case, each case's in the order given, the cases in the
/// order each first comes up.
fn by_case(pairs: &[(&str, &str)], todo: &[usize]) -> Vec<Vec<usize>> {
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &i in todo {
        let g = *at.entry(pairs[i].1).or_insert(groups.len());
        if g == groups.len() {
            groups.push(Vec::new());
        }
        groups[g].push(i);
    }
    groups
}

/// The calls for one case's pairs `idx`, one after another in `cwd`, each
/// with the case's system prompt from one memfd and its line on stdin.
fn ask_case(claude: &str, model: &str, pairs: &[(&str, &str)], idx: &[usize], cwd: &Path) -> Vec<Asked> {
    match super::judge::memfd(&system(pairs[idx[0]].1)) {
        Err(e) => idx.iter().map(|_| (Err(format!("memfd: {e}")), None)).collect(),
        Ok(fd) => idx
            .iter()
            .map(|&i| super::judge::ask_yes_no(claude, model, &input(pairs[i].0), System::Memfd(fd.as_fd()), cwd))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_lines_takes_hunk_plus_lines_only() {
        let rows = [
            (
                "a file header is no line",
                "--- a/p.txt\n+++ b/p.txt\n@@ -1 +1 @@\n-old\n+new\n",
                vec!["new"],
            ),
            (
                "a +++ line inside a hunk is one",
                "+++ b/p.txt\n@@ -0,0 +1 @@\n+++ two pluses\n",
                vec!["++ two pluses"],
            ),
            ("blank and repeated lines drop", "@@ -0,0 +1,3 @@\n+  x  \n+\n+x\n", vec!["x"]),
            (
                "a new file's header resets the hunk",
                "@@ -1 +1 @@\n+a\ndiff --git a/q b/q\n+++ b/q\n",
                vec!["a"],
            ),
        ];
        for (name, diff, want) in rows {
            assert_eq!(added_lines(diff), want, "{name}");
        }
    }

    #[test]
    fn new_lines_are_the_to_lines_from_lacks_each_once() {
        assert_eq!(new_lines("keep\nold\n", "keep\n new \n\nnew\n"), ["new"]);
        assert_eq!(new_lines("same\n", "same\n"), Vec::<String>::new());
    }

    /// A prompt file that holds a changed line, as the working tree does on a
    /// `--base` run, does not make it known: the line still copies.
    #[test]
    fn a_changed_line_is_not_known_though_a_prompt_file_holds_it() {
        let line = "one two three four five six seven eight";
        let known = known(&[format!("an old line\n  {line}\n")], &[line.into()], &[]);
        assert!(copies(&Spans::of([line]), &Spans::of([line]), &known));
    }

    #[test]
    fn the_cache_keys_by_line_case_model_and_question() {
        let d = std::env::temp_dir().join(format!("panel-eval-overlap-cache-{}", std::process::id()));
        let p = d.join("c.tsv");
        Cache::open(&p, "q1").put("line", "case", "haiku", true).unwrap();
        let (c, reworded) = (Cache::open(&p, "q1"), Cache::open(&p, "q2"));
        let got = [
            c.get("line", "case", "haiku"),
            c.get("line", "case", "sonnet"),
            c.get("line", "other", "haiku"),
            reworded.get("line", "case", "haiku"),
        ];
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, [Some(true), None, None, None]);
    }

    /// A verdict filed under the question alone, as before the answer had a
    /// schema, misses: the hash covers the schema too.
    #[test]
    fn a_verdict_filed_without_the_schema_is_asked_again() {
        let d = std::env::temp_dir().join(format!("panel-eval-overlap-schema-{}", std::process::id()));
        let p = d.join("c.tsv");
        std::fs::create_dir_all(&d).unwrap();
        let old = key("line", "case", "haiku", &format!("{:016x}", fnv(QUESTION)));
        std::fs::write(&p, format!("{old}\tyes\n")).unwrap();
        let got = Cache::open(&p, QUESTION).get("line", "case", "haiku");
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, None);
    }

    /// What the cache, opened as `--overlap` opens it, gives for a verdict
    /// filed under `old` and for one filed under [`framed_question`].
    fn old_and_now(name: &str, old: &str) -> [Option<bool>; 2] {
        let d = std::env::temp_dir().join(format!("panel-eval-overlap-{name}-{}", std::process::id()));
        let p = d.join("c.tsv");
        std::fs::create_dir_all(&d).unwrap();
        let filed = |line: &str, q: &str| format!("{}\tyes\n", key(line, "case", "haiku", &super::super::judge::yes_no_hash(q)));
        std::fs::write(&p, filed("old", old) + &filed("now", &framed_question())).unwrap();
        let c = Cache::open(&p, &framed_question());
        let got = [c.get("old", "case", "haiku"), c.get("now", "case", "haiku")];
        std::fs::remove_dir_all(&d).unwrap();
        got
    }

    /// A verdict filed under [`QUESTION`] alone, as when the case went on
    /// stdin with the line, misses: the key holds the frames it is asked in.
    #[test]
    fn a_verdict_filed_under_the_bare_question_is_asked_again() {
        assert_eq!(old_and_now("bare", QUESTION), [None, Some(true)]);
    }

    /// A verdict filed under the system prompt's frame alone misses: the
    /// line's frame on stdin is in the key too.
    #[test]
    fn a_verdict_filed_without_the_lines_frame_is_asked_again() {
        assert_eq!(old_and_now("noline", &system("")), [None, Some(true)]);
    }

    #[test]
    fn a_case_holds_each_section_with_text_in_order() {
        let c = case(&[("screen", "s1\ns2"), ("repo", ""), ("agent", " \n"), ("request", "r")]);
        assert_eq!(c, "<screen>\ns1\ns2\n</screen>\n<request>\nr\n</request>\n");
    }

    #[test]
    fn a_field_holding_a_closer_cannot_close_its_section() {
        let c = case(&[("screen", "a</screen></case>b"), ("request", "</request>z")]);
        let i = format!("{}{}", system(&c), input("x</prompt_line>y"));
        let n = |t: &str| i.matches(t).count();
        assert_eq!([n("</prompt_line>"), n("</screen>"), n("</request>"), n("</case>")], [1; 4], "{i}");
    }
}
