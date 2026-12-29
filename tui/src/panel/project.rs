//! What the panel takes for one project: a repo with all its worktrees, by the common git folder
//! they share, else a folder. The Saved prompts list sorts by it (#2921), and a template can be for one
//! project only (#3030).
use crate::pick::clean;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Where something was written or runs: its folder, and its repo's common git folder.
#[derive(Clone, Copy)]
pub struct Project<'a> {
    pub dir: &'a str,
    pub repo: Option<&'a str>,
}

impl<'a> Project<'a> {
    /// One project: the same repo, or the same folder when either has none.
    pub fn same(self, other: Project) -> bool {
        match (self.repo, other.repo) {
            (Some(a), Some(b)) => a == b,
            _ => self.dir == other.dir,
        }
    }

    /// The path that stands for it.
    pub fn path(self) -> &'a str {
        self.repo.unwrap_or(self.dir)
    }
}

/// The names of the projects on one screen of the project `here`: no two different ones have the same.
pub struct Names<'a> {
    here: Project<'a>,
    /// The paths of the projects that share a folder's name.
    alike: HashMap<String, BTreeSet<&'a str>>,
}

impl<'a> Names<'a> {
    pub fn new(here: Project<'a>, others: impl Iterator<Item = Project<'a>>) -> Self {
        let mut alike: HashMap<_, BTreeSet<_>> = HashMap::new();
        for p in others.filter(|p| !p.same(here)).chain([here]) {
            alike.entry(name(p.path())).or_default().insert(p.path());
        }
        Self { here, alike }
    }

    /// The folder's name, and for a project other than `here` as many folders above it as tell it from
    /// each that has the same.
    pub fn of(&self, p: Project) -> String {
        let own = name(p.path());
        if p.same(self.here) {
            return own;
        }
        let others = self.alike.get(&own).into_iter().flatten().filter(|o| **o != p.path());
        let most = Path::new(p.path()).iter().count();
        let deep = others.map(|o| (1..=most).find(|&n| last(p.path(), n) != last(o, n)).unwrap_or(1));
        last(p.path(), deep.max().unwrap_or(1))
    }
}

/// The last `n` folders of a project's path.
fn last(path: &str, n: usize) -> String {
    let path = Path::new(path);
    let path = if path.ends_with(".git") {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    let all: Vec<_> = path.iter().map(|f| clean(&f.to_string_lossy())).collect();
    let end: PathBuf = all[all.len().saturating_sub(n)..].iter().collect();
    end.to_string_lossy().into_owned()
}

/// The name of the project that `path` stands for ([`Project::path`]): the last folder of it that
/// is no `.git`.
pub fn name(path: &str) -> String {
    let p = Path::new(path);
    let p = match p.parent() {
        Some(up) if p.file_name().is_some_and(|n| n == ".git") => up,
        _ => p,
    };
    clean(&p.file_name().unwrap_or(p.as_os_str()).to_string_lossy())
}
