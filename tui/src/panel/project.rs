//! What the panel takes for one project: a repo with all its worktrees, by the common git folder
//! they share, else a folder. The History sorts by it (#2921), and a template can be for one
//! project only (#3030).
use crate::pick::clean;
use std::io::ErrorKind;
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

/// Whether `dir`, for which git gave no repo, is in none, so that the folder is the project. A git
/// that failed or was too slow says the same as one that found none, so a `.git` above `dir`, or a
/// folder that cannot be read, is an error.
pub fn no_repo(dir: &str) -> Result<(), String> {
    let real = std::fs::canonicalize(dir).map_err(|e| format!("this pane's folder cannot be read: {e}"))?;
    let none = |up: &Path| matches!(std::fs::symlink_metadata(up.join(".git")), Err(e) if e.kind() == ErrorKind::NotFound);
    if real.ancestors().all(none) {
        Ok(())
    } else {
        Err("git did not say which repo this pane's folder is in".into())
    }
}
