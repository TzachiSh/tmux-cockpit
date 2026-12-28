//! The system prompts, shipped in the binary. A file of the same name under
//! `$XDG_CONFIG_HOME/tmux-cockpit/prompts/` wins over the shipped text.
use super::envelope::OutType;

pub const WRITE: &str = include_str!("../../prompts/write.txt");
pub const WRITE_EXAMPLES: &str = include_str!("../../prompts/write.examples.txt");
pub const EXPLAIN: &str = include_str!("../../prompts/explain.txt");
pub const FIX: &str = include_str!("../../prompts/fix.txt");
/// Appended to the write prompt only for an explore-first write (#416), so the
/// shipped write prompt, and an owner's override of it, stay as they are.
pub const WRITE_EXPLORE: &str = include_str!("../../prompts/write.explore.txt");
/// Appended to the Explain prompt only for a local Explain, which reads the pane's
/// folder (#1647, #1649), so an Explain that reads nothing sends the Explain prompt alone.
pub const EXPLAIN_EXPLORE: &str = include_str!("../../prompts/explain.explore.txt");
pub const ASK_CODE: &str = include_str!("../../prompts/ask-code.txt");
pub const TEMPLATE: &str = include_str!("../../prompts/template.txt");

/// The write and Explain file stems [`load`] reads, under the config's prompts
/// folder: their loaders below read these names, and [`WRITE_FILES`] and
/// [`EXPLAIN_FILES`] group them by the call that reads them, so a report of
/// overrides names what a call can read (#1721).
pub const WRITE_STEM: &str = "write";
pub const WRITE_EXAMPLES_STEM: &str = "write.examples";
pub const WRITE_EXPLORE_STEM: &str = "write.explore";
pub const EXPLAIN_STEM: &str = "explain";
pub const EXPLAIN_EXPLORE_STEM: &str = "explain.explore";

/// The files a write call can read: the template, the example pool and, for an
/// explore-first write, the explore section ([`write_noted`], [`write_explore_noted`]).
pub const WRITE_FILES: &[&str] = &[WRITE_STEM, WRITE_EXAMPLES_STEM, WRITE_EXPLORE_STEM];

/// The files an Explain call can read: the template and, for a local Explain, the
/// reading section ([`explain_noted`], [`explain_explore_noted`]).
pub const EXPLAIN_FILES: &[&str] = &[EXPLAIN_STEM, EXPLAIN_EXPLORE_STEM];

/// The core examples always go; the rest of the 9 come from `when`, then `fill`.
const SENT: usize = 9;
const EXTRA: usize = 2;

/// What the write examples are picked by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    pub out: OutType,
    pub window: &'static str,
    /// the write carries a bare ref (#590): its example goes first
    pub bare_refs: bool,
}

/// `tmux-cockpit/prompts` in the config folder of [`crate::store::xdg_dir`], where the user's own prompts are.
pub(crate) fn dir_in(config_home: Option<&str>, home: Option<&str>) -> Option<std::path::PathBuf> {
    Some(crate::store::xdg_dir(config_home, home, ".config")?.join("tmux-cockpit/prompts"))
}

/// `name` is the file stem: write, write.examples, write.explore, explain, explain.explore,
/// template or fix. An override
/// that exists but cannot be read falls back to `shipped`, and the note says why. With no
/// config folder ([`crate::store::xdg_dir`]) there is no override (#1597).
pub fn load(name: &str, shipped: &str) -> (String, Option<String>) {
    let var = |k| std::env::var(k).ok();
    let Some(p) = dir_in(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref()).map(|d| d.join(format!("{name}.txt"))) else {
        return (shipped.trim_end_matches('\n').to_string(), None);
    };
    let (text, note) = match std::fs::read_to_string(&p) {
        Ok(t) => (t, None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (shipped.to_string(), None),
        Err(e) => {
            let note = format!("cannot read {}: {e}; using the shipped prompt", p.display());
            crate::out::err_line(format_args!("cockpit-tui: {note}"));
            (shipped.to_string(), Some(note))
        }
    };
    (text.trim_end_matches('\n').to_string(), note)
}

/// FNV-1a 64's offset basis, the hash of no bytes.
pub const FNV_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a: stable across Rust releases, unlike `DefaultHasher`, so hashes from
/// two toolchains compare.
pub fn fnv(s: &str) -> u64 {
    fnv_from(FNV_BASIS, s.as_bytes())
}

/// FNV-1a 64 of `bytes` from the hash `h`: [`FNV_BASIS`] to start, or an earlier hash to go
/// on with it. The crate's one FNV-1a.
pub fn fnv_from(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The hash of prompt texts as [`load`] returned them, in the order given:
/// [`fnv`] over the texts joined by NUL, as 16 hex digits.
pub fn files_hash(texts: &[&str]) -> String {
    format!("{:016x}", fnv(&texts.join("\0")))
}

/// The write prompt, a note for each override that could not be read, and
/// [`files_hash`] of the template and example pool this call read (#711).
pub fn write_noted(ctx: &Ctx) -> (String, Option<String>, String) {
    let (w, note, (template, pool)) = write_loaded(ctx);
    (w, note, files_hash(&[&template, &pool]))
}

/// [`write_noted`], with the template and pool it rendered.
fn write_loaded(ctx: &Ctx) -> (String, Option<String>, (String, String)) {
    let (pool, n1) = load(WRITE_EXAMPLES_STEM, WRITE_EXAMPLES);
    let (template, n2) = load(WRITE_STEM, WRITE);
    let notes: Vec<String> = n2.into_iter().chain(n1).collect();
    let note = (!notes.is_empty()).then(|| notes.join("; "));
    (render(&template, Some(&examples(&pool, ctx))), note, (template, pool))
}

/// [`write_noted`], then the explore section: the prompt of a write that may
/// read the repo first. Its own file, `write.explore.txt`, overrides it. The
/// hash covers the explore text too.
pub fn write_explore_noted(ctx: &Ctx) -> (String, Option<String>, String) {
    let (write, note, (template, pool)) = write_loaded(ctx);
    explored(write, note, &[&template, &pool], WRITE_EXPLORE_STEM, WRITE_EXPLORE)
}

/// `prompt`, which `note` and the files `read` came with, then the explore section in
/// `name` (shipped as `shipped`): the prompt of a call that reads the pane's folder. The
/// notes join, and the hash covers `read` and the section as loaded.
fn explored(prompt: String, note: Option<String>, read: &[&str], name: &str, shipped: &str) -> (String, Option<String>, String) {
    let (explore, n2) = load(name, shipped);
    let notes: Vec<String> = note.into_iter().chain(n2).collect();
    let note = (!notes.is_empty()).then(|| notes.join("; "));
    let mut texts = read.to_vec();
    texts.push(&explore);
    let hash = files_hash(&texts);
    (format!("{prompt}\n\n{}", render(&explore, None)), note, hash)
}

/// The Explain prompt, a note when its override could not be read, and
/// [`files_hash`] of the template this call read (#711, #1405).
pub fn explain_noted() -> (String, Option<String>, String) {
    let (t, note) = load(EXPLAIN_STEM, EXPLAIN);
    let hash = files_hash(&[&t]);
    (render(&t, None), note, hash)
}

/// [`explain_noted`], then the reading section: the prompt of a local Explain
/// (#1647). Its own file, `explain.explore.txt`, overrides it, and the hash covers
/// it too (#1649).
pub fn explain_explore_noted() -> (String, Option<String>, String) {
    let (t, note) = load(EXPLAIN_STEM, EXPLAIN);
    explored(render(&t, None), note, &[&t], EXPLAIN_EXPLORE_STEM, EXPLAIN_EXPLORE)
}

pub fn fix_noted() -> (String, Option<String>) {
    let (t, note) = load("fix", FIX);
    (render(&t, None), note)
}

/// The template form's `p` (#2922); `template.txt` under the config dir overrides it.
pub fn template_noted() -> (String, Option<String>) {
    let (t, note) = load("template", TEMPLATE);
    (render(&t, None), note)
}

/// The viewer's ask (#365); `ask-code.txt` under the config dir overrides it.
pub fn ask_code_noted() -> (String, Option<String>) {
    let (t, note) = load("ask-code", ASK_CODE);
    (render(&t, None), note)
}

pub fn write(ctx: &Ctx) -> String {
    write_noted(ctx).0
}

/// Called by the panel eval example, which CI compiles with --all-targets.
pub fn write_explore(ctx: &Ctx) -> String {
    write_explore_noted(ctx).0
}

pub fn explain() -> String {
    explain_noted().0
}

pub fn fix() -> String {
    fix_noted().0
}

pub fn platform() -> String {
    let what = if super::is_termux() {
        "an Android tablet or phone running Termux"
    } else {
        "a Linux terminal"
    };
    format!("{what} (tmux; windows run Claude Code, shells, editors and ssh sessions)")
}

const ABOUT_USER: &str = "The user may type fast, so expect typos and missing words.";

/// Fills `{{platform}}`, `{{about_user}}`, `{{home}}` and `{{examples}}`; twice,
/// because the examples carry `{{home}}`. An unknown name is left as written.
pub fn render(template: &str, examples: Option<&str>) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let platform = platform();
    let mut vals = vec![("platform", platform.as_str()), ("home", &home), ("about_user", ABOUT_USER)];
    vals.extend(examples.map(|e| ("examples", e)));
    fill(&fill(template, &vals), &vals)
}

fn fill(s: &str, vals: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let n = after.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
        match vals.iter().find(|(k, _)| *k == &after[..n]) {
            Some((_, v)) if n > 0 && after[n..].starts_with("}}") => {
                out.push_str(v);
                rest = &after[n + 2..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

struct Example<'a> {
    attrs: Vec<(&'a str, &'a str)>,
    body: &'a str,
}

impl Example<'_> {
    fn get(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| *a == k).map(|(_, v)| *v)
    }
}

/// `<example k="v" ...>body</example>`; the pool's comment and attributes are
/// never sent, only the bodies.
fn pool(text: &str) -> Vec<Example<'_>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].find("<example").map(|i| at + i) {
        at = i + 8;
        let rest = &text[at..];
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let Some(close) = rest[gt + 1..].find("</example>") else { break };
        out.push(Example {
            attrs: attrs(&rest[..gt]),
            body: &rest[gt + 1..gt + 1 + close],
        });
        at += gt + 1 + close + 10;
    }
    out
}

fn attrs(s: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(eq) = rest.find("=\"") {
        let key_start = rest[..eq]
            .char_indices()
            .rev()
            .take_while(|(_, c)| super::is_word(*c))
            .last()
            .map_or(eq, |(k, _)| k);
        let v = &rest[eq + 2..];
        let Some(q) = v.find('"') else { break };
        if key_start < eq {
            out.push((&rest[key_start..eq], &v[..q]));
        }
        rest = &v[q + 1..];
    }
    out
}

/// The `<examples>` block for the write prompt, in pool order.
pub fn examples(pool_text: &str, ctx: &Ctx) -> String {
    let pool = pool(pool_text);
    let core: Vec<usize> = (0..pool.len())
        .filter(|&i| pool[i].get("core").is_some_and(|v| !v.is_empty()))
        .collect();
    let want: Vec<String> = [
        ctx.bare_refs.then(|| "refs:bare".to_string()),
        (ctx.out != OutType::Auto).then(|| format!("out:{}", ctx.out.as_str())),
        Some(format!("window:{}", ctx.window)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut extra: Vec<usize> = Vec::new();
    for w in &want {
        for (i, e) in pool.iter().enumerate() {
            if !core.contains(&i) && !extra.contains(&i) && e.get("when").unwrap_or("").split_whitespace().any(|x| x == w) {
                extra.push(i);
            }
        }
    }
    extra.truncate(EXTRA);
    let mut fills: Vec<(i64, usize)> = (0..pool.len())
        .filter_map(|i| Some((pool[i].get("fill")?.parse().ok()?, i)))
        .collect();
    fills.sort();
    for (_, i) in fills {
        if core.len() + extra.len() >= SENT {
            break;
        }
        if !core.contains(&i) && !extra.contains(&i) {
            extra.push(i);
        }
    }
    let bodies: Vec<String> = (0..pool.len())
        .filter(|i| core.contains(i) || extra.contains(i))
        .take(SENT)
        .map(|i| format!("<example>{}</example>", pool[i].body))
        .collect();
    format!("<examples>\n{}\n</examples>", bodies.join("\n"))
}
