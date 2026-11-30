//! The overlap check (#710): does an edited prompt line paraphrase a held-out
//! case? N-gram checks miss a paraphrase, so a judge model answers yes or no
//! to [`QUESTION`] for each changed line and each `holdout: yes` case, reading
//! the case's text sections ([`case`]). The rig prints a flagged pair's case
//! id and prompt line, never the case's text, so whoever edits the prompt
//! stays blind to the held-out cases. Verdicts are cached by (line hash, case
//! hash, model, question hash).

use super::fnv;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The judge's system prompt, its whole rubric. Written in general words, from
/// no held-out case.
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

/// The overlap judge's default model. On the same pairs and question, haiku
/// caught 2 and then 3 of 6 mirror lines and the #702 leak in 1 of 2 runs,
/// sonnet 6 of 6 in both runs and the leak in both (docs/tui.md). The reply
/// judges keep haiku: this one grades no reply of sonnet's.
pub const DEFAULT_MODEL: &str = "sonnet";

/// The hash of [`QUESTION`], part of each cache key.
pub fn question_hash() -> String {
    format!("{:016x}", fnv(QUESTION))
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

/// What the judge reads on stdin for one pair: the line, escaped, and a
/// [`case`]'s text, whose sections are escaped already.
pub fn input(line: &str, case: &str) -> String {
    format!("<prompt_line>\n{}\n</prompt_line>\n<case>\n{case}</case>\n", esc(line))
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
            .filter_map(|(k, v)| match v {
                "yes" => Some((k.to_string(), true)),
                "no" => Some((k.to_string(), false)),
                _ => None,
            })
            .collect();
        let question = format!("{:016x}", fnv(question));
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
/// call each, `jobs` at a time; new verdicts go to the cache.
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

/// One call for each pair in `todo`, in a scratch dir of the judge's own.
fn ask_all(claude: &str, model: &str, pairs: &[(&str, &str)], todo: &[usize], jobs: usize) -> Vec<Asked> {
    let fail = |e: String| todo.iter().map(|_| (Err(e.clone()), None)).collect();
    let root = match super::judge::Scratch::new() {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let system = root.0.join("overlap-question.txt");
    if let Err(e) = std::fs::write(&system, QUESTION) {
        return fail(format!("{}: {e}", system.display()));
    }
    super::judge::each(todo.len(), jobs, |n| {
        let i = todo[n];
        let (line, case) = pairs[i];
        ask(claude, model, &input(line, case), &system, &root.0.join(format!("o{i}")))
    })
}

/// One judge call ([`super::judge::ask_quiet`]), its answer read as yes or no.
/// Its errors name what went wrong and never carry the judge's answer, which may
/// quote the case.
fn ask(claude: &str, model: &str, input: &str, system: &Path, cwd: &Path) -> Asked {
    let (answer, usd) = super::judge::ask_quiet(claude, model, input, system, cwd);
    let v = answer.and_then(|a| super::purpose::parse_answer(&a).map_err(|_| "an answer that is not yes or no".to_string()));
    (v, usd)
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

    #[test]
    fn a_case_holds_each_section_with_text_in_order() {
        let c = case(&[("screen", "s1\ns2"), ("repo", ""), ("agent", " \n"), ("request", "r")]);
        assert_eq!(c, "<screen>\ns1\ns2\n</screen>\n<request>\nr\n</request>\n");
    }

    #[test]
    fn a_field_holding_a_closer_cannot_close_its_section() {
        let c = case(&[("screen", "a</screen></case>b"), ("request", "</request>z")]);
        let i = input("x</prompt_line>y", &c);
        let n = |t: &str| i.matches(t).count();
        assert_eq!([n("</prompt_line>"), n("</screen>"), n("</request>"), n("</case>")], [1; 4], "{i}");
    }
}
