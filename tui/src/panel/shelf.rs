//! The folders of the saved templates (#2922): this project's, then the ones for every project (#3030).
use super::template::{FILE_MAX, Form, Id, Owner};
use crate::board::read_small;
use crate::store::{remove_names, shown};
use std::path::Path;

/// One template's file.
#[derive(Clone)]
pub struct Saved {
    /// Its name is the file's with no `.json`.
    pub id: Id,
    /// What the file held when it was listed, or why it cannot be read. A link and a folder cannot.
    pub seen: Result<String, String>,
    /// The form on it, or why there is none.
    pub form: Result<Form, String>,
}

/// The templates of `project`, when it is known, then the global ones.
pub fn list(templates: &Path, project: Option<&str>) -> Result<Vec<Saved>, String> {
    let mut all = match project {
        Some(path) => of(templates, &Owner::Only(path.into()))?,
        None => vec![],
    };
    all.extend(of(templates, &Owner::Every)?);
    Ok(all)
}

/// How many templates [`list`] has, with none of them read.
pub fn count(templates: &Path, project: Option<&str>) -> Result<usize, String> {
    let own = project.map(|p| names(templates, &Owner::Only(p.into()))).transpose()?;
    Ok(own.map_or(0, |all| all.len()) + names(templates, &Owner::Every)?.len())
}

/// The name of every template of `owner`. No folder yet is no templates.
fn names(templates: &Path, owner: &Owner) -> Result<Vec<String>, String> {
    let Some(dir) = &owner.present(templates)? else { return Ok(vec![]) };
    let cannot = |e| format!("cannot read {}: {e}", shown(dir));
    let mut all = vec![];
    for f in std::fs::read_dir(dir).map_err(cannot)? {
        let Ok(file) = f.map_err(cannot)?.file_name().into_string() else {
            continue;
        };
        // a hidden one is a write another panel has not finished
        let Some(name) = file.strip_suffix(".json").filter(|n| !n.starts_with('.')) else {
            continue;
        };
        all.push(name.into());
    }
    Ok(all)
}

/// Every template of `owner`, by name.
fn of(templates: &Path, owner: &Owner) -> Result<Vec<Saved>, String> {
    let mut all = vec![];
    for name in names(templates, owner)? {
        let id = Id {
            owner: owner.clone(),
            name,
        };
        let seen = read_small(&id.file(templates), FILE_MAX);
        let form = seen.clone().and_then(|s| Form::read(&id, &s));
        all.push(Saved { id, seen, form });
    }
    all.sort_by(|a, b| a.id.name.cmp(&b.id.name));
    Ok(all)
}

/// Deletes the template `id` while its file still holds `seen`, so one that was changed since it
/// was listed, and a link or a folder of that name, are left as they are.
pub fn delete(templates: &Path, id: &Id, seen: &str) -> Result<(), String> {
    if !read_small(&id.file(templates), FILE_MAX).is_ok_and(|now| now == seen) {
        return Err("it was changed or deleted meanwhile, see the list".into());
    }
    remove_names(&id.owner.dir(templates), &[&format!("{}.json", id.name)]).map(|_| ())
}
