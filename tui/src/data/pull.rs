//! The open pull request of the branch an agent works on (#3439), as Claude Code's status line names it: a pane keeps what
//! its own line said last, and the board shows an agent the newest of the panes in its folder and on its branch. No agent is
//! told. [`super::github`] has its state, and the one of a branch that no line names.
use crate::panel::changes::owner_repo;
use serde_json::Value;

/// The pane option with [`Said`]: `<kind> <number> <owner/repo> <folder> <branch> <second>`, `none - -` in place of the first
/// three, and `-` for a repo that is not on github.com.
pub const PR: &str = "@cockpit_pr";

/// A pull request of GitHub, or a merge request of GitLab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Pull {
    merge: bool,
    number: u64,
    /// `owner/repo` on github.com, else `-`
    repo: String,
}

impl Pull {
    /// The payload's `pr`, none for a kind cockpit doesn't know. The address is outside text, so only a repo that passes
    /// the check of a remote's is kept.
    pub fn read(pr: &Value) -> Option<Pull> {
        let merge = match &pr["kind"] {
            Value::Null => false,
            k if k == "mr" => true,
            _ => return None,
        };
        let number = pr["number"].as_u64().filter(|n| *n > 0)?;
        let repo = pr["url"].as_str().filter(|_| !merge).and_then(|url| {
            let (repo, _) = url.strip_prefix("https://github.com/")?.split_once("/pull/")?;
            owner_repo(repo)
        });
        Some(Pull {
            merge,
            number,
            repo: repo.unwrap_or("-".into()),
        })
    }

    /// The one with `number` in `repo` on github.com.
    pub fn on_github(repo: &str, number: u64) -> Pull {
        Pull {
            merge: false,
            number,
            repo: repo.into(),
        }
    }

    /// Its repo and its number, for one on github.com. GitHub's numbers have 31 bits.
    pub fn github(&self) -> Option<(&str, u64)> {
        (!self.merge && self.repo != "-" && self.number <= i32::MAX as u64).then_some((&self.repo, self.number))
    }

    /// Whether it is the one with `number` in `repo`, an `owner/repo` on github.com, which ignores the case of both names.
    pub fn is(&self, repo: &str, number: &str) -> bool {
        self.repo.eq_ignore_ascii_case(repo) && self.number.to_string() == number
    }

    /// `#12`, or `!12` as GitLab writes a merge request.
    pub fn name(&self) -> String {
        format!("{}{}", if self.merge { '!' } else { '#' }, self.number)
    }
}

/// A folder and the branch it is on, each as a sum, as [`crate::name::mark`] makes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    tree: String,
    branch: String,
}

impl Place {
    /// None for a folder in no repo and one on no branch.
    pub fn new(tree: &str, branch: &str) -> Option<Place> {
        (!tree.is_empty() && !branch.is_empty()).then(|| Place {
            tree: crate::name::mark(tree),
            branch: crate::name::mark(branch),
        })
    }

    /// The place of the folder `dir`, read with no git started.
    pub fn at(dir: &str) -> Option<Place> {
        let (tree, _) = super::activein::repo_at(dir)?;
        Place::new(&tree, &super::fleet::branch_at(dir)?)
    }
}

/// What a pane's status line said last of a place, and the unix second it first said so.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Said {
    pull: Option<Pull>,
    place: Place,
    at: u64,
}

impl Said {
    /// The value of [`PR`], none for any other shape.
    pub fn parse(v: &str) -> Option<Said> {
        let [kind, number, repo, tree, branch, at] = v.split(' ').collect::<Vec<_>>()[..] else {
            return None;
        };
        let pull = match kind {
            "none" => None,
            "pr" | "mr" => Some(Pull {
                merge: kind == "mr",
                number: number.parse().ok()?,
                repo: if repo == "-" { repo.into() } else { owner_repo(repo)? },
            }),
            _ => return None,
        };
        let place = Place {
            tree: tree.into(),
            branch: branch.into(),
        };
        let at = at.parse().ok()?;
        Some(Said { pull, place, at })
    }

    fn value(&self) -> String {
        let pull = match &self.pull {
            Some(p) => format!("{} {} {}", if p.merge { "mr" } else { "pr" }, p.number, p.repo),
            None => "none - -".into(),
        };
        format!("{pull} {} {} {}", self.place.tree, self.place.branch, self.at)
    }
}

/// What [`PR`] gets when a status line names `pull` at `now` in the place that `here` reads, and the option holds `had`:
/// `None` to leave it, `Some(None)` to take it off.
///
/// Claude Code names no pull request before it has found one, so a line with none says something only where the pane named
/// one before. After a switch of the branch its line can still have the one of the branch before, so the same one counts
/// for no second place, and it is held at a detached head until a line has none. A branch that is renamed, or checked out in
/// another folder, looks the same, so it gets its number back only after such a line.
pub fn heard(had: &str, pull: Option<Pull>, here: impl Fn() -> Option<Place>, now: u64) -> Option<Option<String>> {
    if had.is_empty() && pull.is_none() {
        return None; // most lines, which read no folder
    }
    let Some(place) = here() else {
        return pull.is_none().then_some(None);
    };
    match Said::parse(had) {
        Some(o) if o.pull == pull && (pull.is_some() || o.place == place) => return None,
        Some(o) if o.place == place => {}
        _ if pull.is_none() => return Some(None),
        _ => {}
    }
    Some(Some(Said { pull, place, at: now }.value()))
}

/// The pull request of `place`: what the newest of `said` has for it.
pub fn of<'a>(place: &Place, said: impl Iterator<Item = &'a Said>) -> Option<&'a Pull> {
    said.filter(|s| s.place == *place)
        .max_by_key(|s| (s.at, s.pull.is_some()))?
        .pull
        .as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two panes' lines in turn, and what the board shows for the branch after each.
    #[test]
    fn a_branch_has_the_open_pull_request_that_the_newest_status_line_names() {
        let [pay, main, far] = [("/shop", "pay"), ("/shop", "main"), ("/far", "pay")].map(|(t, b)| Place::new(t, b));
        let gh = |n: u64| format!(r#"{{"number":{n},"url":"https://github.com/acme/shop/pull/{n}","review_state":"pending"}}"#);
        let (twelve, fourteen) = (gh(12), gh(14));
        let mr = r#"{"number":7,"url":"https://gitlab.com/acme/shop/-/merge_requests/7","kind":"mr"}"#;
        let new = r#"{"number":9,"url":"https://github.com/acme/shop/pull/9","kind":"patch"}"#;
        let mut held = [String::new(), String::new()];
        for (i, (pane, line, here, shown, why)) in [
            (0, "null", &pay, None, "none is found yet"),
            (0, &twelve, &pay, Some("#12"), "it is found"),
            (1, "null", &pay, Some("#12"), "a claude that just started hides none"),
            (1, &fourteen, &pay, Some("#14"), "the newer one counts"),
            (1, "null", &pay, None, "the pane that named it says that it is closed"),
            (0, &twelve, &pay, None, "the same again is no news"),
            (0, &twelve, &main, None, "its line still has the one of the branch before"),
            (0, "null", &main, None, "main has none"),
            (1, mr, &pay, Some("!7"), "a merge request of GitLab"),
            (1, new, &pay, None, "a kind cockpit doesn't know"),
            (0, &twelve, &pay, Some("#12"), "it is open again"),
            (0, &twelve, &None, Some("#12"), "a detached head"),
            (0, &twelve, &main, Some("#12"), "a late line after the detached head"),
            (
                0,
                &twelve,
                &far,
                Some("#12"),
                "a late line in another folder, on a branch of that name",
            ),
            (0, "null", &None, None, "a detached head, and the line has caught up"),
        ]
        .into_iter()
        .enumerate()
        {
            let pull = Pull::read(&serde_json::from_str(line).unwrap());
            if let Some(v) = heard(&held[pane], pull, || here.clone(), i as u64) {
                held[pane] = v.unwrap_or_default();
            }
            let said: Vec<Said> = held.iter().filter_map(|v| Said::parse(v)).collect();
            let of = |p: &Option<Place>| of(p.as_ref().unwrap(), said.iter()).map(Pull::name);
            assert_eq!(of(&pay).as_deref(), shown, "{why}: {held:?}");
            assert_eq!((of(&main), of(&far)), (None, None), "{why}: {held:?}");
        }
        // the address is outside text
        let repo = |url: &str| Pull::read(&serde_json::json!({"number": 3, "url": url})).unwrap().repo;
        assert_eq!(repo("https://github.com/acme/shop/pull/3"), "acme/shop");
        for url in [
            "https://github.com/acme/#(touch x)/pull/3",
            "https://github.com/a/b/c/pull/3",
            "https://ghe.example/a/b/pull/3",
        ] {
            assert_eq!(repo(url), "-", "{url}");
        }
    }
}
