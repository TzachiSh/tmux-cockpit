//! `cockpit-tui layout plan <save>` (#1691): what a restore of a save would do on the live
//! server, per window and per pane, adding only what is missing. docs/tui.md, "Layout saves".
use crate::data::LayoutPane;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// What a restore does with one saved window.
#[derive(Debug, PartialEq)]
pub(super) struct WindowPlan {
    pub session: String,
    pub saved_index: u32,
    pub name: String,
    pub auto_name: bool,
    pub layout: String,
    pub fate: WindowFate,
}

#[derive(Debug, PartialEq)]
pub(super) enum WindowFate {
    /// A live window is this one; nothing in it changes.
    There { index: u32 },
    /// Made at `index`; `held_by` names the window at the saved index when that one was taken;
    /// `new_session` for the first window of a session that is not live.
    Add { index: u32, held_by: Option<String>, new_session: bool },
}

/// Each saved window's fate against the live panes, in the save's order. A session matches by
/// name. A window named by hand matches by its name wherever it is; one tmux names (`auto_name`)
/// by its index. A live window matches one saved window at most, a name match first.
pub(super) fn windows(save: &Value, live: &[LayoutPane]) -> Result<Vec<WindowPlan>, String> {
    let mut out = Vec::new();
    for s in save["sessions"].as_array().ok_or("the save holds no sessions")? {
        let session = s["name"].as_str().ok_or("a session of the save has no name")?;
        let saved = s["windows"]
            .as_array()
            .ok_or_else(|| format!("session {session} of the save holds no windows"))?
            .iter()
            .map(|w| saved_window(session, w))
            .collect::<Result<Vec<_>, _>>()?;
        // the session's live windows, index to name; the planned ones join them
        let mut held: BTreeMap<u32, String> = BTreeMap::new();
        for p in live.iter().filter(|p| p.session == session) {
            held.entry(p.window).or_insert_with(|| p.window_name.clone());
        }
        let session_live = !held.is_empty();
        // a hand-set name first, each live window once
        let mut taken: BTreeSet<u32> = BTreeSet::new();
        let by_name: Vec<Option<u32>> = saved
            .iter()
            .map(|w| {
                let i = held
                    .iter()
                    .find(|(i, n)| !w.auto_name && **n == w.name && !taken.contains(*i))
                    .map(|(i, _)| *i)?;
                taken.insert(i);
                Some(i)
            })
            .collect();
        for (k, w) in saved.into_iter().enumerate() {
            let fate = match by_name[k] {
                Some(index) => WindowFate::There { index },
                None if w.auto_name && held.contains_key(&w.index) && !taken.contains(&w.index) => {
                    taken.insert(w.index);
                    WindowFate::There { index: w.index }
                }
                None => add(&mut held, &w, !session_live && k == 0)?,
            };
            out.push(WindowPlan {
                session: session.to_string(),
                saved_index: w.index,
                name: w.name,
                auto_name: w.auto_name,
                layout: w.layout,
                fate,
            });
        }
    }
    Ok(out)
}

struct SavedWindow {
    index: u32,
    name: String,
    auto_name: bool,
    layout: String,
}

fn saved_window(session: &str, w: &Value) -> Result<SavedWindow, String> {
    let bad = || format!("a window of session {session} in the save is not a saved window");
    Ok(SavedWindow {
        index: w["index"].as_u64().and_then(|i| u32::try_from(i).ok()).ok_or_else(bad)?,
        name: w["name"].as_str().ok_or_else(bad)?.to_string(),
        auto_name: w["auto_name"].as_bool().ok_or_else(bad)?,
        layout: w["layout"].as_str().ok_or_else(bad)?.to_string(),
    })
}

/// `w` added at its saved index when no window holds it, else at the first free one above,
/// naming the window that held it; the index is then held.
fn add(held: &mut BTreeMap<u32, String>, w: &SavedWindow, new_session: bool) -> Result<WindowFate, String> {
    let (index, held_by) = match held.get(&w.index) {
        None => (w.index, None),
        Some(by) => {
            let free = (w.index..=u32::MAX).find(|i| !held.contains_key(i)).ok_or("no window index is free")?;
            (free, Some(by.clone()))
        }
    };
    held.insert(index, w.name.clone());
    Ok(WindowFate::Add { index, held_by, new_session })
}

#[cfg(test)]
mod tests {
    use super::super::tests::shell;
    use super::*;
    use serde_json::json;

    fn live(s: &str, w: u32, name: &str, auto_name: bool) -> LayoutPane {
        LayoutPane { window_name: name.into(), auto_name, ..shell(s, w, 0, "/a") }
    }

    fn win(index: u32, name: &str, auto_name: bool) -> Value {
        json!({ "index": index, "name": name, "auto_name": auto_name, "layout": "lay", "panes": [] })
    }

    fn save(sessions: Value) -> Value {
        json!({ "schema_version": 2, "sessions": sessions })
    }

    fn fates(save: &Value, live: &[LayoutPane]) -> Vec<(String, u32, WindowFate)> {
        windows(save, live).unwrap().into_iter().map(|w| (w.session, w.saved_index, w.fate)).collect()
    }

    fn add(index: u32, held_by: Option<&str>, new_session: bool) -> WindowFate {
        WindowFate::Add { index, held_by: held_by.map(String::from), new_session }
    }

    #[test]
    fn a_session_not_live_is_added_whole() {
        let s = save(json!([{ "name": "s", "windows": [win(0, "a", false), win(1, "b", true)] }]));
        assert_eq!(
            fates(&s, &[live("t", 0, "x", true)]),
            [("s".into(), 0, add(0, None, true)), ("s".into(), 1, add(1, None, false))]
        );
    }

    #[test]
    fn a_hand_named_window_is_matched_by_name_wherever_it_is() {
        let s = save(json!([{ "name": "s", "windows": [win(3, "api", false)] }]));
        assert_eq!(fates(&s, &[live("s", 5, "api", false)]), [("s".into(), 3, WindowFate::There { index: 5 })]);
    }

    #[test]
    fn a_hand_named_window_whose_index_is_held_goes_to_the_next_free() {
        let s = save(json!([{ "name": "s", "windows": [win(3, "api", false)] }]));
        let l = [live("s", 3, "build", false), live("s", 4, "x", true)];
        assert_eq!(fates(&s, &l), [("s".into(), 3, add(5, Some("build"), false))]);
    }

    #[test]
    fn an_automatic_window_is_matched_by_its_index() {
        let s = save(json!([{ "name": "s", "windows": [win(2, "2.1.318", true)] }]));
        assert_eq!(fates(&s, &[live("s", 2, "zsh", true)]), [("s".into(), 2, WindowFate::There { index: 2 })]);
        assert_eq!(fates(&s, &[live("s", 0, "zsh", true)]), [("s".into(), 2, add(2, None, false))]);
    }

    #[test]
    fn two_hand_windows_of_one_name_match_one_to_one() {
        let s = save(json!([{ "name": "s", "windows": [win(1, "api", false), win(2, "api", false)] }]));
        assert_eq!(
            fates(&s, &[live("s", 7, "api", false)]),
            [("s".into(), 1, WindowFate::There { index: 7 }), ("s".into(), 2, add(2, None, false))]
        );
    }

    /// The live `api` at 1 is the saved `api`, by its name; the saved automatic window at 1 is
    /// then not it, so it is added at the next free index.
    #[test]
    fn a_live_window_matched_by_name_is_not_matched_again_by_index() {
        let s = save(json!([{ "name": "s", "windows": [win(0, "api", false), win(1, "zsh", true)] }]));
        assert_eq!(
            fates(&s, &[live("s", 1, "api", false)]),
            [("s".into(), 0, WindowFate::There { index: 1 }), ("s".into(), 1, add(2, Some("api"), false))]
        );
    }
}
