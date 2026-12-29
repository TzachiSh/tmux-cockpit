//! What the panel takes for one project: a repo with all its worktrees, by the common git folder
//! they share, else a folder. The Saved prompts list sorts by it (#2921), and a template can be for one
//! project only (#3030).
use crate::pick::clean;
use std::path::Path;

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

    /// Its name on a screen of the project `here`: another one whose folder has the same name has the folder
    /// above in it too.
    pub fn named(self, here: Project) -> String {
        let own = name(self.path());
        let path = Path::new(self.path().trim_end_matches("/.git"));
        match path.parent() {
            Some(up) if !self.same(here) && own == name(here.path()) => format!("{}/{own}", name(&up.to_string_lossy())),
            _ => own,
        }
    }

    /// The path that stands for it.
    pub fn path(self) -> &'a str {
        self.repo.unwrap_or(self.dir)
    }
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
