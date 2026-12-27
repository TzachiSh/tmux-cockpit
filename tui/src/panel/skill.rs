//! A saved template written as a Claude Code skill (#2924), by the page
//! code.claude.com/docs/en/skills. Claude Code runs and replaces parts of a SKILL.md's text, some
//! with no escape, so that file holds only cockpit's words and the arguments. The prompt is in a
//! file beside it, which Claude reads as it is.
use super::action::read_small;
use super::prompts::fnv;
use super::template::{Form, Row};
use crate::store::{create_file, replace_if, shown};
use serde_json::json;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const MAIN_FILE: &str = "SKILL.md";
/// The largest file of a skill read back.
const READ_MAX: u64 = 4 * 1024 * 1024;
/// The page: a skill of yours with one of these names does not load, in any capitals.
const RESERVED: [&str; 5] = ["synced", "anthropic-skills", "ship", "ship-local", "steward"];
/// What runs or is replaced in a SKILL.md and has no escape, for the one text of the person there.
const RUNS: [&str; 3] = ["!`", "```!", "${CLAUDE_"];

/// It tells a file a person edited from one as it was written. It is no guard against someone who
/// wants to fool it.
fn hash(text: &str) -> String {
    format!("{:016x}", fnv(text))
}

/// The two files of a skill.
#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    /// The line that starts it, with its arguments in their order.
    pub line: String,
    main: String,
    prompt: String,
    /// Each secret in it, by kind and place, never the secret.
    pub secrets: Vec<String>,
}

impl Skill {
    pub fn new(name: &str, form: &Form) -> Result<Self, String> {
        let low = name.to_lowercase();
        if RESERVED.contains(&low.as_str()) {
            return Err(format!(
                "Claude Code loads no skill of yours named {name}: save the template under another name"
            ));
        }
        let rows = &form.rows;
        for r in rows {
            // the page does not say where a name ends, so none may start another
            let starts = |q: &&Row| q.name != r.name && q.name.to_lowercase().starts_with(&r.name.to_lowercase());
            if let Some(q) = rows.iter().find(starts) {
                return Err(format!("the place {} starts the name of {}: rename one with ^E", r.name, q.name));
            }
            if r.name.eq_ignore_ascii_case("arguments") {
                return Err("Claude Code keeps the name arguments for itself: rename that place with ^E".into());
            }
            if form.says(&format!("<<{}>>", r.name)) {
                return Err(format!(
                    "the prompt has the text <<{0}>> of its own, as the place {0} would be written",
                    r.name
                ));
            }
        }
        if let Some(run) = RUNS.iter().find(|s| form.about.contains(**s)) {
            return Err(format!(
                "what the template is for holds {run}, which Claude Code would act on: change it with ^E"
            ));
        }
        let prompt = prompt_file(form);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        let list = |open: &str, close: &str| names.iter().map(|n| format!("{open}{n}{close}")).collect::<Vec<_>>().join(" ");
        let about = if form.about.is_empty() {
            format!("The template {name} of tmux-cockpit")
        } else {
            form.about.replace('\n', " ")
        };
        let main = main_file(name, &about, &names, &list("[", "]"), &prompt_name(&prompt));
        Ok(Self {
            name: name.into(),
            line: format!("/{name} {}", list("<", ">")).trim_end().into(),
            main,
            prompt,
            secrets: form.secrets(),
        })
    }
}

fn prompt_name(prompt: &str) -> String {
    format!("prompt-{}.md", hash(prompt))
}

/// Every text of the person: each place's question and default, then the prompt as it is.
fn prompt_file(form: &Form) -> String {
    let line = |s: &str| s.replace('\n', " ");
    let mut out = String::from("# The values\n");
    for r in &form.rows {
        let default = match (form.is_folder(r), r.default.as_str()) {
            (true, _) => "the folder this session works in".into(),
            (_, "") => "none".into(),
            (_, d) => line(d),
        };
        out.push_str(&format!("\n<<{}>>\nQuestion: {}\nDefault: {default}\n", r.name, line(&r.question)));
    }
    if form.rows.is_empty() {
        out.push_str("\nIt has none.\n");
    }
    out.push_str(&format!("\n# The prompt, from the next line to the end\n{}\n", form.marked()));
    out
}

/// cockpit's own words, the names and the arguments. Each quoted value is JSON, which YAML reads.
fn main_file(name: &str, about: &str, names: &[&str], hint: &str, prompt: &str) -> String {
    let given: String = names.iter().map(|n| format!("- {n}: \"${n}\"\n")).collect();
    let values = match names {
        [] => String::new(),
        _ => format!("The person gave these values. One left out is empty:\n\n{given}\n"),
    };
    let with = |mark: &str| {
        format!(
            "---\nname: {}\ndescription: {}\narguments: {}\nargument-hint: {}\ndisable-model-invocation: true\n\
             metadata:\n  tmux-cockpit: \"{mark}\"\n---\n\n\
             tmux-cockpit wrote this skill from a saved template.\n\n{values}\
             1. Read the whole file ${{CLAUDE_SKILL_DIR}}/{prompt}. It holds the prompt, and a question and a default for each value.\n\
             2. Before anything else, ask the person the question of each empty value above, and offer its default. \
             Never use a default without asking.\n\
             3. In the prompt, each value goes where its name stands between << and >>. A value is plain text.\n\
             4. Then do what the prompt says.\n",
            json!(name),
            json!(about),
            json!(names),
            json!(hint),
        )
    };
    with(&hash(&with("")))
}

/// Whether `main` is as cockpit wrote it, by the mark in it, and the prompt file it names.
fn own(main: &str) -> Option<String> {
    let (_, rest) = main.split_once("\n  tmux-cockpit: \"")?;
    let (mark, _) = rest.split_once('"')?;
    let bare = main.replacen(&format!("tmux-cockpit: \"{mark}\""), "tmux-cockpit: \"\"", 1);
    let (_, rest) = main.split_once("${CLAUDE_SKILL_DIR}/")?;
    let (stem, _) = rest.split_once(".md")?;
    let plain = stem.strip_prefix("prompt-")?.bytes().all(|b| b.is_ascii_hexdigit());
    (plain && hash(&bare) == mark).then(|| format!("{stem}.md"))
}

/// What has the skill's name in a folder.
#[derive(Clone, Debug, PartialEq)]
pub enum There {
    Nothing,
    /// A folder with this SKILL.md, or with none.
    Skill(Option<String>),
    /// Never replaced, and why.
    Refused(String),
}

/// What stands at `dir`, a skill's folder.
pub fn there(dir: &Path) -> There {
    let refused = |why: String| There::Refused(why);
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return There::Nothing,
        Err(e) => return refused(format!("cannot read {}: {e}", shown(dir))),
        Ok(m) if m.is_dir() => {}
        Ok(m) if m.is_symlink() => return refused(format!("{} is a link, so it is left as it is", shown(dir))),
        Ok(_) => return refused(format!("{} is not a folder, so it is left as it is", shown(dir))),
    }
    let main = dir.join(MAIN_FILE);
    match std::fs::symlink_metadata(&main) {
        Err(e) if e.kind() == ErrorKind::NotFound => There::Skill(None),
        _ => match read_small(&main, READ_MAX) {
            Ok(s) => There::Skill(Some(s)),
            Err(why) => refused(format!("{} is left as it is: {why}", shown(&main))),
        },
    }
}

/// The files of the skill at `dir` a person changed or cockpit did not write, for the question.
/// `Err` says so of it, and `Ok` names the prompt file in use, as cockpit wrote it.
fn by_hand(dir: &Path, main: Option<&str>) -> Result<String, String> {
    let Some(main) = main else {
        return Err("it has no SKILL.md, and its other files stay".into());
    };
    let Some(prompt) = own(main) else {
        return Err("its SKILL.md was edited by hand or is not cockpit's, and is replaced. Its other files stay".into());
    };
    match read_small(&dir.join(&prompt), READ_MAX) {
        Ok(p) if prompt_name(&p) == prompt => Ok(prompt),
        Err(_) if !dir.join(&prompt).exists() => Err(format!("its {prompt} is gone")),
        _ => Err(format!("its {prompt} was edited by hand, and stays")),
    }
}

/// One folder a skill can go to.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub label: String,
    /// The folder that holds `skills`, `commands` and `agents`.
    pub base: PathBuf,
    pub project: bool,
}

impl Target {
    /// The `.claude` folder of the repo at `top`.
    pub fn project(label: String, top: &Path) -> Self {
        Self {
            label,
            base: top.join(".claude"),
            project: true,
        }
    }

    pub fn account(name: &str, base: PathBuf) -> Self {
        Self {
            label: format!("all projects, account {name}"),
            base,
            project: false,
        }
    }

    /// Why nothing can be written there, as it stands now: an account's folder has to be there, and
    /// a repo's `.claude/skills` may not lead out of the repo.
    pub fn no(&self) -> Option<String> {
        let base = &self.base;
        if !self.project {
            return (!base.is_dir()).then(|| format!("{} is not there, and cockpit makes no account's folder", shown(base)));
        }
        let real = |p: &Path| std::fs::canonicalize(p);
        let inside = |p: PathBuf| match (std::fs::symlink_metadata(&p), real(&p), base.parent().map(real)) {
            (Err(e), ..) if e.kind() == ErrorKind::NotFound => true,
            (_, Ok(p), Some(Ok(top))) => p.starts_with(top),
            _ => false,
        };
        let ok = inside(base.clone()) && inside(base.join("skills"));
        (!ok).then(|| "its .claude/skills leads out of the repo or cannot be read".into())
    }

    pub fn dir(&self, skill: &str) -> PathBuf {
        self.base.join("skills").join(skill)
    }
}

/// What a write did.
#[derive(Debug, PartialEq)]
pub enum Wrote {
    Done,
    /// Something is there now that was not agreed to.
    Asks(There),
}

/// Writes `s` to `t`. Something of that name is replaced only while it is still `agreed`. A new
/// skill is made whole in a folder beside and renamed in place. In one that is there the new prompt
/// is written first under its own name, then SKILL.md, which names it, is replaced by a rename: a
/// stop at any moment leaves the old pair or the new one.
pub fn write(s: &Skill, t: &Target, agreed: Option<&There>) -> Result<Wrote, String> {
    if let Some(why) = t.no() {
        return Err(why);
    }
    let dir = t.dir(&s.name);
    let now = there(&dir);
    if let There::Refused(why) = now {
        return Err(why);
    }
    if now != There::Nothing && Some(&now) != agreed {
        return Ok(Wrote::Asks(now));
    }
    let failed = |(p, e): (PathBuf, std::io::Error)| format!("cannot write {}: {e}", shown(&p));
    let at = |p: &Path, e| failed((p.to_path_buf(), e));
    let skills = t.base.join("skills");
    let pid = std::process::id();
    let put = |to: &Path| {
        let (tmp, file) = (to.join(format!(".prompt.{pid}")), to.join(prompt_name(&s.prompt)));
        match create_file(to, &tmp, &file, s.prompt.as_bytes()).map_err(failed)? {
            false if !read_small(&file, READ_MAX).is_ok_and(|p| p == s.prompt) => {
                Err(format!("{} is there with another text: remove it first", shown(&file)))
            }
            _ => Ok(()),
        }
    };
    let main = dir.join(MAIN_FILE);
    let tmp = |to: &Path| to.join(format!(".skill.{pid}"));
    let There::Skill(old) = &now else {
        // `.claude` of a repo may be missing too, an account's folder never is by now
        std::fs::create_dir_all(&skills).map_err(|e| at(&skills, e))?;
        let new = skills.join(format!(".{}.{pid}", s.name));
        std::fs::create_dir(&new).map_err(|e| at(&new, e))?;
        let made = put(&new)
            .and_then(|()| create_file(&new, &tmp(&new), &new.join(MAIN_FILE), s.main.as_bytes()).map_err(failed))
            .and_then(|_| match there(&dir) {
                There::Nothing => std::fs::rename(&new, &dir).map(|()| Wrote::Done).map_err(|e| at(&dir, e)),
                x => Ok(Wrote::Asks(x)),
            });
        if !matches!(made, Ok(Wrote::Done)) {
            // only what this call made
            let _ = std::fs::remove_file(new.join(prompt_name(&s.prompt)));
            let _ = std::fs::remove_file(new.join(MAIN_FILE));
            let _ = std::fs::remove_dir(&new);
        }
        return made;
    };
    put(&dir)?;
    let done = match old {
        Some(old) => {
            let same = || read_small(&main, READ_MAX).is_ok_and(|m| m == *old);
            replace_if(&dir, &tmp(&dir), &main, s.main.as_bytes(), same)
        }
        None => create_file(&dir, &tmp(&dir), &main, s.main.as_bytes()),
    };
    if !done.map_err(failed)? {
        return Ok(Wrote::Asks(there(&dir)));
    }
    // the old prompt goes only as cockpit wrote it: one edited by hand is the person's
    if let Some(old) = old.as_deref().and_then(own).filter(|p| *p != prompt_name(&s.prompt)) {
        let old = dir.join(&old);
        if read_small(&old, READ_MAX).is_ok_and(|p| old.ends_with(prompt_name(&p))) {
            std::fs::remove_file(&old).map_err(|e| format!("the skill is written, but the old prompt stays: {}: {e}", shown(&old)))?;
        }
    }
    Ok(Wrote::Done)
}

/// The export of one template, while [`super::app::View::Export`] is on screen.
pub struct Export {
    pub skill: Skill,
    pub targets: Vec<Target>,
    /// What the screen says under each target, read once as it opens. The write looks again.
    pub notes: Vec<Vec<String>>,
    /// What is not among them, and why.
    pub without: Vec<String>,
    pub sel: usize,
}

impl Export {
    pub fn new(skill: Skill, targets: Vec<Target>, without: Vec<String>) -> Self {
        let mut e = Self {
            skill,
            targets,
            notes: vec![],
            without,
            sel: 0,
        };
        e.notes = e.targets.iter().map(|t| e.about(t)).collect();
        e
    }

    fn about(&self, t: &Target) -> Vec<String> {
        let now = there(&t.dir(&self.skill.name));
        let refused = match &now {
            There::Refused(why) => Some(why.clone()),
            _ => t.no(),
        };
        if let Some(why) = refused {
            return vec![format!("not possible: {why}")];
        }
        let mut say = vec![self.asks(t, &now).unwrap_or_else(|| "nothing of that name is there".into())];
        if t.project {
            say.push("git sees the new files unless they are ignored".into());
        }
        say.extend(
            self.agents(t)
                .iter()
                .map(|p| format!("the subagent {} has this name too, and stays", shown(p))),
        );
        say
    }

    pub fn target(&self) -> Option<&Target> {
        self.targets.get(self.sel)
    }

    /// What else `/<name>` starts for `t`, of which only one can run: by its folder's or file's
    /// name, or by the `name` in a SKILL.md, which starts a skill as its folder's name does.
    pub fn rivals(&self, t: &Target) -> Vec<PathBuf> {
        let name = &self.skill.name;
        let meets = |o: &&Target| o.base == t.base || o.project != t.project;
        let of = |o: &Target| {
            let by_name = [
                (o.base != t.base).then(|| o.dir(name)),
                Some(o.base.join("commands").join(format!("{name}.md"))),
            ];
            let mut found: Vec<PathBuf> = by_name.into_iter().flatten().filter(|p| p.symlink_metadata().is_ok()).collect();
            let skills = std::fs::read_dir(o.base.join("skills")).into_iter().flatten().flatten();
            let others = skills.map(|f| f.path()).filter(|p| *p != o.dir(name));
            // Claude Code follows a link here, so this does too
            let named = |p: &PathBuf| std::fs::canonicalize(p.join(MAIN_FILE)).is_ok_and(|main| has_name(&main, name));
            found.extend(others.filter(named));
            found
        };
        let mut all: Vec<PathBuf> = self.targets.iter().filter(meets).flat_map(of).collect();
        all.sort();
        all
    }

    /// The subagents of that name in `t` or beside it. They are another thing, and stay.
    pub fn agents(&self, t: &Target) -> Vec<PathBuf> {
        let meets = |o: &&Target| o.base == t.base || o.project != t.project;
        let mut found = vec![];
        for o in self.targets.iter().filter(meets) {
            agents_named(&o.base.join("agents"), &self.skill.name, 3, &mut found);
        }
        found
    }

    /// Why a yes is needed before a write to `t`, where `now` stands. `None` when it is not.
    pub fn asks(&self, t: &Target, now: &There) -> Option<String> {
        let mut why = vec![];
        if let There::Skill(main) = now {
            let dir = t.dir(&self.skill.name);
            why.push(match by_hand(&dir, main.as_deref()) {
                Err(hand) => format!("a skill {} is there: {hand}", self.skill.name),
                Ok(old) if old == prompt_name(&self.skill.prompt) => {
                    format!("the skill {} is there, with this same prompt", self.skill.name)
                }
                Ok(old) => format!(
                    "the skill {} is there, as cockpit wrote it, and its {old} goes away",
                    self.skill.name
                ),
            });
        }
        for p in self.rivals(t) {
            why.push(format!("/{} starts {} too, and only one of them runs", self.skill.name, shown(&p)));
        }
        if !self.skill.secrets.is_empty() {
            why.push(format!("it would hold {}", self.skill.secrets.join(", ")));
        }
        (!why.is_empty()).then(|| why.join("; "))
    }
}

/// Whether the front matter of the file `path` has the `name` field `name`.
fn has_name(path: &Path, name: &str) -> bool {
    let text = read_small(path, READ_MAX).unwrap_or_default();
    let named = |l: &str| l.strip_prefix("name:").is_some_and(|n| n.trim().trim_matches(['"', '\'']) == name);
    text.lines().skip(1).take_while(|l| *l != "---").any(named)
}

/// The files under `dir` whose `name` field is `name`, as Claude Code tells subagents apart.
fn agents_named(dir: &Path, name: &str, deep: usize, found: &mut Vec<PathBuf>) {
    let Ok(files) = std::fs::read_dir(dir) else { return };
    for f in files.flatten().take(500) {
        let path = f.path();
        match f.file_type() {
            Ok(t) if t.is_dir() && deep > 0 => agents_named(&path, name, deep - 1, found),
            Ok(t) if t.is_file() && path.extension().is_some_and(|x| x == "md") => {
                if has_name(&path, name) {
                    found.push(path);
                }
            }
            _ => {}
        }
    }
}

/// The folders to choose from: each account's, `first` being the folder the pane's claude reads, then
/// the project's, `top` its root and `common` its repo's git folder. In a linked worktree with no
/// `.claude/skills` Claude Code reads the main checkout's, and making one there would hide those.
pub fn targets(
    accounts: Vec<(String, PathBuf)>,
    first: Option<&Path>,
    project: Result<(PathBuf, Option<PathBuf>), String>,
) -> (Vec<Target>, Vec<String>) {
    let mut all: Vec<Target> = vec![];
    let (own, others): (Vec<_>, Vec<_>) = accounts.into_iter().partition(|(_, d)| Some(d.as_path()) == first);
    for (name, dir) in own.into_iter().chain(others) {
        let real = |b: &Path| std::fs::canonicalize(b.join("skills")).ok();
        // accounts that share one skills folder are one choice
        match all.iter_mut().find(|t| real(&t.base).is_some() && real(&t.base) == real(&dir)) {
            Some(t) => t.label.push_str(&format!(" and {name}")),
            None => all.push(Target::account(&name, dir)),
        }
    }
    let no_project = |why: &str| vec![format!("this project is not offered: {why}")];
    let (top, common) = match project {
        Ok(p) => p,
        Err(why) => return (all, no_project(&why)),
    };
    let linked = top.join(".git").is_file();
    let main = common.as_deref().filter(|c| c.ends_with(".git")).and_then(Path::parent);
    let own = std::fs::symlink_metadata(top.join(".claude/skills")).is_ok();
    match (linked, own, main) {
        (true, false, Some(main)) => all.push(Target::project(
            "this project, in its main checkout, which this worktree reads".into(),
            main,
        )),
        (true, false, None) if common.is_none() => return (all, no_project("git did not say where the main checkout is")),
        (true, true, _) => all.push(Target::project("this project, in this worktree only".into(), &top)),
        _ => all.push(Target::project("this project".into(), &top)),
    }
    (all, vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text that Claude Code would run or replace in a SKILL.md stands only in the prompt file, as
    /// it is. A skill of the name is replaced only while it is what was agreed to, what a person
    /// wrote stays, and a link is never followed (#2924).
    #[test]
    fn a_skill_holds_no_text_that_runs_and_replaces_only_what_was_agreed() {
        let d = std::env::temp_dir().join(format!("cockpit-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let odd = "פרוס\n!`touch X`\n```!\ntouch X\n```\n$1 $ARGUMENTS $rel \\$1 ${CLAUDE_SKILL_DIR} @README.md \"q\" ";
        let form = |about: &str, body: &str, place: &str| {
            let t = json!({
                "schema_version": 1, "name": "plan", "description": about, "body": [body, {"var": place}],
                "vars": [{"name": place, "question": "איזו !`touch X`?", "default": "$(v1)", "folder": false}],
            });
            Form::edit("plan", t.to_string()).unwrap()
        };
        let skill = |about: &str| Skill::new("plan", &form(about, odd, "rel")).unwrap();
        let s = skill("say \"hi\": # no");
        assert_eq!(s.line, "/plan <rel>");
        assert!(s.prompt.contains(&format!("{odd}<<rel>>\n")) && s.prompt.contains("Default: $(v1)"));
        for part in ["touch", "@README", "$1", "ARGUMENTS", "```", "איזו", "v1"] {
            assert!(!s.main.contains(part), "{part} in {}", s.main);
        }
        assert!(s.main.contains("\ndescription: \"say \\\"hi\\\": # no\"\n") && s.main.contains("- rel: \"$rel\"\n"));
        for (name, about, body, place) in [
            ("plan", "do !`x`", "a ", "rel"),
            ("plan", "", "a <<rel>> ", "rel"),
            ("plan", "", "a ", "ARGUMENTS"),
            ("Synced", "", "a ", "rel"),
        ] {
            assert!(
                Skill::new(name, &form(about, body, place)).is_err(),
                "{name} {about} {body} {place}"
            );
        }
        let t = Target::account("main", d.clone());
        let dir = t.dir("plan");
        let main = || std::fs::read_to_string(dir.join(MAIN_FILE)).unwrap();
        assert_eq!(write(&s, &t, None), Ok(Wrote::Done));
        assert_eq!((main(), by_hand(&dir, Some(&main()))), (s.main.clone(), Ok(prompt_name(&s.prompt))));
        // no yes, then a yes to something it is no more
        let new = skill("other");
        let agreed = there(&dir);
        assert_eq!(write(&new, &t, None), Ok(Wrote::Asks(agreed.clone())));
        std::fs::write(dir.join(MAIN_FILE), "mine").unwrap();
        assert!(matches!(write(&new, &t, Some(&agreed)), Ok(Wrote::Asks(_))));
        assert_eq!(main(), "mine");
        assert!(by_hand(&dir, Some("mine")).is_err());
        // a yes to that one, with another prompt: a file edited by hand stays
        std::fs::write(dir.join(prompt_name(&s.prompt)), "my prompt").unwrap();
        let other = Skill::new("plan", &form("", "short ", "rel")).unwrap();
        assert_eq!(write(&other, &t, Some(&there(&dir))), Ok(Wrote::Done));
        assert_eq!(main(), other.main);
        assert_eq!(std::fs::read_to_string(dir.join(prompt_name(&s.prompt))).unwrap(), "my prompt");
        assert_eq!(std::fs::read_to_string(dir.join(prompt_name(&other.prompt))).unwrap(), other.prompt);
        std::fs::rename(&dir, d.join("real")).unwrap();
        std::os::unix::fs::symlink(d.join("real"), &dir).unwrap();
        assert!(write(&s, &t, Some(&there(&dir))).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
