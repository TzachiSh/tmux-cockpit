//! The settings the user changed, kept over a tmux restart (#3129): `settings.json` in cockpit's config
//! folder, `{"schema":1,"set":{"@cockpit_panel_key":"g"}}`. `cockpit-tui settings load`, which
//! `cockpit.tmux` runs before it reads an option, sets each value there, so a saved value wins over
//! tmux.conf and every reader still asks tmux alone. docs/reference/options.md, "Saved settings".
use super::{ALL, Change, refused, safe};
use crate::branch::semi_esc;
use crate::data::{every_global, tmux_write_said};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema: u32,
    set: BTreeMap<String, String>,
}

/// The option that says what the last load set.
const MARK: &str = "@cockpit_saved";
const FILE_MAX: u64 = 64 * 1024;
/// The bytes after which a tmux call takes no more values: it refuses one of about 16 KB.
const CALL_MAX: usize = 4000;
/// So that the mark, which holds each value twice, fits in one call.
const VALUE_MAX: usize = 1000;

/// What a load set for one option, and the value before it: tmux.conf's, or None when it was unset.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Was {
    set: String,
    before: Option<String>,
}
type Marks = BTreeMap<String, Was>;

fn path() -> Option<PathBuf> {
    let var = |n| std::env::var(n).ok();
    let config = crate::store::xdg_dir(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref(), ".config")?;
    Some(config.join("tmux-cockpit/settings.json"))
}

/// The file's values, none when there is no file. Err says why nothing in it counts: a value there can be
/// a command cockpit runs, so only a file that this user alone can write is read.
fn read(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let (f, m) = match crate::store::open_unfollowed(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err("it is a link".into()),
        opened => opened.map_err(|e| e.to_string())?,
    };
    if !m.is_file() || m.len() > FILE_MAX {
        return Err("it is not a small regular file".into());
    }
    if m.uid() != crate::store::euid() {
        return Err("another user owns it".into());
    }
    if m.mode() & 0o022 != 0 {
        return Err("other users can write it: chmod 600".into());
    }
    let mut body = String::new();
    f.take(FILE_MAX).read_to_string(&mut body).map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("it is no JSON, line {}", e.line()))?;
    if json["schema"].as_u64().is_some_and(|s| s > 1) {
        return Err("a newer cockpit wrote it".into());
    }
    match serde_json::from_value::<Saved>(json) {
        Ok(saved) if saved.schema == 1 => Ok(saved.set),
        _ => Err("it does not hold schema 1 and a set of texts".into()),
    }
}

/// Why the load leaves `v` out, or None when it counts.
fn left_out(option: &str, v: &str, fits: &impl Fn(&super::Setting, &str) -> bool) -> Option<String> {
    let Some(s) = ALL.iter().find(|s| s.option == option) else {
        return Some("is no setting of cockpit".into());
    };
    if s.change == Change::Never {
        return Some("is only for tmux.conf".into());
    }
    if crate::pick::clean(v) != v {
        return Some("holds a control character".into());
    }
    if v.len() > VALUE_MAX {
        return Some(format!("is longer than {VALUE_MAX} bytes"));
    }
    // unset, a colour gets its default from the load, and empty it would stay empty
    if v.is_empty() && !s.default.is_empty() {
        return Some(format!("is empty, use {}", s.allowed));
    }
    (!fits(s, v)).then(|| format!("is {:?}, use {}", safe(v), s.allowed))
}

/// What to set, None to unset, and the marks after it. An option that still has the value the last load
/// set keeps the value before it. Any other value came later, from tmux.conf at a reload, and is the
/// newer one before. An option that is no longer saved gets its value from before back.
fn plan(saved: &BTreeMap<String, String>, live: &BTreeMap<String, String>, was: &Marks) -> (Vec<(String, Option<String>)>, Marks) {
    let (mut set, mut marks) = (Vec::new(), Marks::new());
    let ours = |o: &String| was.get(o).filter(|w| live.get(o) == Some(&w.set));
    for (o, v) in saved {
        let before = ours(o).map_or_else(|| live.get(o).cloned(), |w| w.before.clone());
        marks.insert(o.clone(), Was { set: v.clone(), before });
        if live.get(o) != Some(v) {
            set.push((o.clone(), Some(v.clone())));
        }
    }
    for o in was.keys().filter(|o| !saved.contains_key(*o)) {
        if let Some(w) = ours(o) {
            set.push((o.clone(), w.before.clone()));
        }
    }
    (set, marks)
}

/// The load. Its text is the hint for the user, empty when every saved value counts.
pub fn load() -> Result<String, String> {
    let path = path().ok_or("HOME and XDG_CONFIG_HOME name no folder")?;
    let name = crate::store::shown(&path);
    let mut saved = match read(&path) {
        Ok(saved) => saved,
        // it changes nothing, not even what an earlier load set
        Err(why) => return Ok(format!("no value in {name} counts: {why}\n")),
    };
    // a newline in a value is read as \x1f
    let live: BTreeMap<String, String> = every_global()?.into_iter().map(|(n, v)| (n, v.replace('\u{1f}', "\n"))).collect();
    let was: Marks = live.get(MARK).and_then(|m| serde_json::from_str(m).ok()).unwrap_or_default();
    let mut out = Vec::new();
    let fits = |s: &super::Setting, v: &str| refused(s, v, &super::tmux_refuses, &super::no_pool).is_none();
    saved.retain(|o, v| {
        let why = left_out(o, v, &fits);
        out.extend(why.iter().map(|why| format!("{} {why}", crate::pick::clean(o))));
        why.is_none()
    });
    let (mut set, marks) = plan(&saved, &live, &was);
    if marks != was {
        // first: an option set with no mark would pass for tmux.conf's own value
        let mark = serde_json::to_string(&marks).map_err(|e| e.to_string())?;
        set.insert(0, (MARK.into(), (!marks.is_empty()).then_some(mark)));
    }
    let send = |args: &[String]| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        tmux_write_said(&args).map_err(|e| format!("not every value of {name} was set: {e}"))
    };
    let mut args: Vec<String> = Vec::new();
    for (option, value) in set {
        if args.iter().map(String::len).sum::<usize>() > CALL_MAX {
            send(&args)?;
            args.clear();
        }
        // twice: a name that tmux cuts under load ends only that one (docs/troubleshooting.md)
        for _ in 0..2 {
            if !args.is_empty() {
                args.push(";".into());
            }
            match &value {
                Some(v) => args.extend(["set-option", "-gq", "--", &option, &semi_esc(v.clone())].map(String::from)),
                None => args.extend(["set-option", "-gqu", &option].map(String::from)),
            }
        }
    }
    if !args.is_empty() {
        send(&args)?;
    }
    Ok(if out.is_empty() {
        String::new()
    } else {
        format!("left out of {name}: {}\n", out.join(" · "))
    })
}
