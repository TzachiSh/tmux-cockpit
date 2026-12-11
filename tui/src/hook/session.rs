//! agent-state session and review-gate's Stop: the pane's session id, its folder and its
//! transcript as pane options (#302, #312, #323, #1691, #1624). `session` takes all three from
//! the payload of SessionStart, UserPromptSubmit and CwdChanged. `session-id` takes the id
//! alone, from review-gate's Stop. Every value is untrusted: each is checked, then set with
//! `set-option -p`, which expands no format, in a call of its own. The pane comes in TMUX_PANE,
//! which each thin entry sets, and the verbs write on it only in a tmux pane, with TMUX set too
//! ([`super::env::Env::tmux_pane`], #2069). A nested claude's hook never gets here: the hook's
//! gate stops it first (#1750, #1992).
use std::path::Path;

/// The payload bytes the edge reads for `session` and `session-id` ([`super::input::read`]'s
/// bound): a key past them is not seen, and its old value stays (#308). UserPromptSubmit carries
/// the whole prompt, so the ids come first in what Claude Code sends.
pub const CAP: usize = 4096;

/// Ends the read at a newline once the payload holds all three keys, as agent-state's `have_ids`
/// did: a payload over several lines is read on until they are in, within [`CAP`].
pub fn ids_in(p: &[u8]) -> bool {
    ["\"session_id\"", "\"transcript_path\"", "\"cwd\""]
        .iter()
        .all(|k| find(p, k.as_bytes()).is_some())
}

/// What the hook takes from a payload, each value checked.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// `session_id`, a session id by [`crate::board::is_session_id`].
    pub sid: Option<String>,
    /// CwdChanged's `new_cwd`, else `cwd`: a whole JSON string naming an existing folder by an
    /// absolute path with no control byte ([`crate::data::workdir::settable`]).
    pub dir: Option<String>,
    /// `transcript_path` resolved, when [`crate::data::transcript::under`] takes it below the
    /// projects dir of `config`.
    pub tp: Option<String>,
    /// The payload is a SessionStart that launched claude: `hook_event_name` `SessionStart` and
    /// `source` `startup` or `resume`, each a whole JSON string as `dir` is read (#2077). Its
    /// `cwd` is the folder claude was started in, where `claude --resume` found the session.
    /// `compact` runs in a claude that started before it, whose folder may have moved since.
    pub launch: bool,
}

/// The ids and the folder in `p`, the payload as read, under the config dir `config`
/// ([`crate::data::config_dir_for`]). `full` is false for `session-id`, which takes the id alone.
pub fn seen(p: &[u8], config: Option<&Path>, full: bool) -> Seen {
    let text = |v: &[u8]| std::str::from_utf8(v).ok().map(str::to_string);
    let sid = json_str(p, "session_id").and_then(text).filter(|s| crate::board::is_session_id(s));
    if !full {
        return Seen { sid, ..Seen::default() };
    }
    let dir = json_whole(p, "new_cwd")
        .filter(|v| !v.is_empty())
        .or_else(|| json_whole(p, "cwd"))
        .and_then(text)
        .filter(|d| crate::data::workdir::settable(d));
    let tp = json_str(p, "transcript_path").and_then(text).and_then(|t| {
        let root = crate::data::transcript::projects_of(config?);
        crate::data::transcript::under(&root, &t)?.to_str().map(str::to_string)
    });
    let launch = matches!(json_whole(p, "hook_event_name"), Some(b"SessionStart"))
        && matches!(json_whole(p, "source"), Some(b"startup" | b"resume"));
    Seen { sid, dir, tp, launch }
}

/// `"key":"value"` in `p`, raw, as lib/hook.sh's json_str took it: the first quoted string after
/// the first colon after the key's first `"key"`. Not a JSON parser: an escaped quote inside the
/// value ends it. A value with no closing quote, cut by [`CAP`], is none.
fn json_str<'a>(p: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let k = format!("\"{key}\"");
    let rest = &p[find(p, k.as_bytes())? + k.len()..];
    let rest = &rest[rest.iter().position(|&b| b == b':')? + 1..];
    let rest = &rest[rest.iter().position(|&b| b == b'"')? + 1..];
    Some(&rest[..rest.iter().position(|&b| b == b'"')?])
}

/// The value of the first `"key":"value"` in `p`, with at most one space after the colon, that is
/// a whole JSON string with no backslash: a value cut by [`CAP`] has no closing quote, and its
/// prefix may well be a real folder. agent-state's regex `"key": ?"([^"\\]*)"`.
fn json_whole<'a>(p: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let k = format!("\"{key}\":");
    let mut from = 0;
    while let Some(i) = find(&p[from..], k.as_bytes()) {
        let mut at = from + i + k.len();
        if p.get(at) == Some(&b' ') {
            at += 1;
        }
        if p.get(at) == Some(&b'"') {
            let v = &p[at + 1..];
            if let Some(end) = v.iter().position(|&b| b == b'"' || b == b'\\')
                && v[end] == b'"'
            {
                return Some(&v[..end]);
            }
        }
        from += i + 1;
    }
    None
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The one read of the pane's options: the pane's own id, the id saved before, the folder the
/// hooks saw last, the folder, and whether the folder as found at the session's start is
/// recorded. tmux answers display-message for a target it cannot find as for no pane, every field
/// empty (#2336), so the pane's id names the pane that answered. A #707 cut empties every
/// expansion after it, so the record test goes last: read whole, it vouches for every field
/// before it.
pub const READ: &str = "#{pane_id}\u{1f}#{@cockpit_session}\u{1f}#{@cockpit_cwd}\u{1f}#{@cockpit_dir}\u{1f}#{?#{@cockpit_dir_before},1,0}";

/// What [`READ`] found.
#[derive(Debug, PartialEq, Eq)]
pub struct Had {
    pub cur: String,
    pub seen: String,
    pub was: String,
    /// @cockpit_dir_before is set.
    pub rec: bool,
}

/// [`READ`]'s answer for `pane`, when `pane` answered for itself ([`crate::data::pane_answer`]): a
/// pane that is gone answers with no id (#2336). The rest is parsed from the right first, since a
/// hand-set folder may hold any byte. None unless the last field is 0 or 1: a cut read.
pub fn had(out: &str, pane: &str) -> Option<Had> {
    let rest = crate::data::pane_answer(pane, out)?;
    let (rest, rec) = rest.rsplit_once('\u{1f}')?;
    let rec = match rec {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    let (cur, rest) = rest.split_once('\u{1f}')?;
    let (seen, was) = rest.split_once('\u{1f}')?;
    Some(Had {
        cur: cur.into(),
        seen: seen.into(),
        was: was.into(),
        rec,
    })
}

/// The tmux calls, in order, for `seen` on `pane` after the read `had`. `full` is false for
/// `session-id`: the id alone, with no folder and no record. `folder` names a folder the hook
/// saw ([`crate::data::folder_name`] at the edge).
///
/// - @cockpit_dir_before (#323), the folder as this session found it, which SessionEnd's `off`
///   puts back: written once, by the first hook with none. "=" and the value, so an empty
///   folder is a record too.
/// - A new id (#315, #1691): the old transcript and start folder dropped, which are not its own
///   (/clear, --resume), then the id, then the folder as @cockpit_resume_dir, so the pane never
///   has one session's folder with another's id. Last, @cockpit_layout_bump, so the new session
///   is in a layout save a second later.
/// - A launch of the id the pane holds ([`Seen::launch`], #2077), as `claude --resume` in the
///   pane that ran that session: its folder as @cockpit_resume_dir, then the bump, at each
///   launch, so a pane whose id was saved with no folder gets one. A launch with no folder
///   writes neither. Any other hook with the same id writes neither: every set-option redraws.
/// - @cockpit_dir and @cockpit_cwd when the agent moved or a new session began, not on every
///   prompt: an agent driving a hand-made worktree with `git -C` sets it itself (#323). With
///   @cockpit_cwd, in its call, @cockpit_folder (#2116): `folder`'s name for the new folder, which
///   the tab, the border and the board show for an agent with no session name. One call, so a
///   move makes no more calls than before.
/// - @cockpit_transcript.
///
/// A trailing `;` in a folder goes as `\\;`: tmux reads one as the end of its command
/// ([`crate::branch::semi_esc`]).
pub fn calls(pane: &str, seen: &Seen, had: &Had, full: bool, folder: &dyn Fn(&str) -> String) -> Vec<Vec<String>> {
    let set = |opt: &str, v: String| -> Vec<String> {
        ["set-option", "-p", "-t", pane, opt]
            .map(String::from)
            .into_iter()
            .chain([v])
            .collect()
    };
    let unset = |opt: &str| -> Vec<String> { ["set-option", "-pu", "-t", pane, opt].map(String::from).to_vec() };
    let mut c: Vec<Vec<String>> = Vec::new();
    if full && !had.rec {
        c.push(set("@cockpit_dir_before", crate::branch::semi_esc(format!("={}", had.was))));
    }
    let new = seen.sid.as_ref().filter(|s| **s != had.cur);
    if let Some(sid) = new {
        c.push(unset("@cockpit_transcript"));
        c.push(unset("@cockpit_resume_dir"));
        c.push(set("@cockpit_session", sid.clone()));
    }
    let launched = seen.launch && seen.sid.is_some();
    if new.is_some() || (launched && seen.dir.is_some()) {
        if let Some(d) = &seen.dir {
            c.push(set("@cockpit_resume_dir", crate::branch::semi_esc(d.clone())));
        }
        c.push(["run-shell", "-C", "#{@cockpit_layout_bump}"].map(String::from).to_vec());
    }
    if let Some(d) = seen.dir.as_ref().filter(|d| **d != had.seen || new.is_some()) {
        c.push(set("@cockpit_dir", crate::branch::semi_esc(d.clone())));
        let mut cwd = set("@cockpit_cwd", crate::branch::semi_esc(d.clone()));
        cwd.push(";".into());
        cwd.extend(set("@cockpit_folder", crate::branch::semi_esc(folder(d.as_str()))));
        c.push(cwd);
    }
    if let Some(t) = &seen.tp {
        c.push(set("@cockpit_transcript", t.clone()));
    }
    c
}

/// A verb at the edge: the read, then the writes. No pane, as out of a tmux pane, a failed or cut
/// read, or a read of no pane, as of one that is gone, writes nothing: the next hook does. A write
/// that fails is dropped, as a hook's write always was.
pub fn run(payload: &[u8], pane: Option<&str>, config: Option<&Path>, full: bool) -> Result<(), String> {
    let Some(pane) = pane else { return Ok(()) };
    let s = seen(payload, config, full);
    let Some(h) = crate::data::tmux(&["display-message", "-p", "-t", pane, READ])
        .as_deref()
        .and_then(|o| had(o, pane))
    else {
        return Ok(());
    };
    let folder = |d: &str| crate::data::folder_name(d, s.tp.as_deref());
    for c in calls(pane, &s, &h, full, &folder) {
        crate::data::tmux_set(&c.iter().map(String::as_str).collect::<Vec<_>>());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    /// A temp dir, removed when the test ends, pass or fail.
    struct Tmp(std::path::PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A fresh temp dir for `name`, this process and this thread.
    fn tmp(name: &str) -> Tmp {
        let t = std::env::temp_dir().join(format!("hook-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        Tmp(t)
    }

    #[test]
    fn json_str_takes_the_first_quoted_value_after_the_key() {
        let p = br#"{"session_id":"abc","transcript_path": "/t/x.jsonl"}"#;
        assert_eq!(json_str(p, "session_id"), Some(&b"abc"[..]));
        assert_eq!(json_str(p, "transcript_path"), Some(&b"/t/x.jsonl"[..]));
        assert_eq!(json_str(br#"{"a":"x\"y"}"#, "a"), Some(&b"x\\"[..]), "an escaped quote ends it");
        assert_eq!(json_str(br#"{"a":"cut"#, "a"), None, "no closing quote");
        assert_eq!(json_str(br#"{"b":"x"}"#, "a"), None);
    }

    #[test]
    fn json_whole_takes_a_whole_string_with_no_backslash() {
        assert_eq!(json_whole(br#"{"cwd":"/a"}"#, "cwd"), Some(&b"/a"[..]));
        assert_eq!(json_whole(br#"{"cwd": "/a"}"#, "cwd"), Some(&b"/a"[..]));
        assert_eq!(json_whole(br#"{"cwd":  "/a"}"#, "cwd"), None, "two spaces");
        assert_eq!(json_whole(br#"{"cwd":"/a\\b","x":{"cwd":"/c"}}"#, "cwd"), Some(&b"/c"[..]));
        assert_eq!(json_whole(br#"{"cwd":"/cut"#, "cwd"), None);
        assert_eq!(json_whole(br#"{"new_cwd":"/n","cwd":"/a"}"#, "cwd"), Some(&b"/a"[..]));
    }

    /// What the edge reads: the payload's first [`CAP`] bytes, up to the newline after the ids.
    fn capped(p: Vec<u8>) -> Vec<u8> {
        super::super::input::read(
            std::io::Cursor::new(p),
            super::super::input::WAIT,
            CAP,
            super::super::input::End::Line(ids_in),
        )
    }

    #[test]
    fn a_payload_over_several_lines_is_read_up_to_the_newline_after_the_ids() {
        let ids = format!("{{\"session_id\":\"{ID}\",\n\"transcript_path\":\"/t\",\n\"cwd\":\"/\"}}");
        let got = capped(format!("{ids}\n{{\"cwd\":\"/x\"}}\n").into_bytes());
        assert_eq!(String::from_utf8_lossy(&got), ids);
        assert_eq!(seen(&got, None, true).dir.as_deref(), Some("/"));
    }

    #[test]
    fn the_ids_count_only_within_the_cap() {
        let mut p = br#"{"prompt":""#.to_vec();
        p.resize(CAP, b'x');
        p.extend_from_slice(format!(r#"","session_id":"{ID}"}}"#).as_bytes());
        assert_eq!(seen(&capped(p), None, true).sid, None);
        let at = format!(r#"{{"session_id":"{ID}""#);
        let mut p = vec![b' '; CAP - at.len()];
        p.extend_from_slice(at.as_bytes());
        assert_eq!(
            seen(&capped(p.clone()), None, false).sid.as_deref(),
            Some(ID),
            "its quote at the last byte"
        );
        p.insert(0, b' ');
        assert_eq!(seen(&capped(p), None, false).sid, None, "its quote one byte past");
    }

    /// #1624: an id with a control byte inside is no session id, and nothing strips it first.
    #[test]
    fn an_id_with_a_control_byte_is_refused() {
        let p = format!("{{\"session_id\":\"{}\u{1}{}\"}}", &ID[..10], &ID[10..]);
        assert_eq!(seen(p.as_bytes(), None, false).sid, None);
    }

    #[test]
    fn the_folder_is_new_cwd_else_cwd_absolute_with_no_control_byte_and_there() {
        let t = tmp("session");
        std::fs::create_dir_all(t.0.join("a")).unwrap();
        let d = t.0.join("a").display().to_string();
        let dir = |p: String| seen(p.as_bytes(), None, true).dir;
        assert_eq!(dir(format!(r#"{{"cwd":"{d}"}}"#)), Some(d.clone()));
        assert_eq!(dir(format!(r#"{{"new_cwd":"","cwd":"{d}"}}"#)), Some(d.clone()), "an empty new_cwd");
        assert_eq!(
            dir(format!(r#"{{"new_cwd":"{d}/gone","cwd":"{d}"}}"#)),
            None,
            "new_cwd chosen, and gone"
        );
        assert_eq!(dir(r#"{"cwd":"tmp"}"#.into()), None, "relative");
        assert_eq!(dir(format!("{{\"cwd\":\"{d}\t\"}}")), None, "a control byte");
    }

    #[test]
    fn the_read_is_whole_only_when_its_last_field_is_0_or_1_and_its_first_the_pane() {
        let h = had("%3\u{1f}s\u{1f}/seen\u{1f}/a\u{1f}b\u{1f}1\n", "%3").unwrap();
        assert_eq!(
            h,
            Had {
                cur: "s".into(),
                seen: "/seen".into(),
                was: "/a\u{1f}b".into(),
                rec: true
            }
        );
        assert!(!had("%3\u{1f}s\u{1f}/x\u{1f}/y\u{1f}0", "%3").unwrap().rec);
        assert_eq!(had("%3\u{1f}s\u{1f}/x\u{1f}/y\u{1f}", "%3"), None, "a cut read");
        assert_eq!(had("", "%3"), None, "no answer");
        // #2336: tmux reads a gone pane as no pane, every field empty, and the record test 0
        assert_eq!(had("\u{1f}\u{1f}\u{1f}\u{1f}0\n", "%3"), None, "a gone pane");
        assert_eq!(had("%4\u{1f}s\u{1f}/x\u{1f}/y\u{1f}0", "%3"), None, "another pane");
    }

    fn argv(c: &[Vec<String>]) -> Vec<String> {
        c.iter().map(|a| a.join(" ")).collect()
    }

    /// A folder's name as the tests take it: its last part.
    fn name(d: &str) -> String {
        d.rsplit('/').next().unwrap_or(d).into()
    }

    /// The calls agent-state session made, in its order (#323, #315, #1691, #1744).
    #[test]
    fn a_new_id_saves_in_the_shells_order() {
        let s = Seen {
            sid: Some(ID.into()),
            dir: Some("/w;".into()),
            tp: Some("/p/t.jsonl".into()),
            launch: false,
        };
        let h = Had {
            cur: "old".into(),
            seen: "/w;".into(),
            was: "/v;".into(),
            rec: false,
        };
        assert_eq!(
            argv(&calls("%1", &s, &h, true, &name)),
            [
                "set-option -p -t %1 @cockpit_dir_before =/v\\;",
                "set-option -pu -t %1 @cockpit_transcript",
                "set-option -pu -t %1 @cockpit_resume_dir",
                format!("set-option -p -t %1 @cockpit_session {ID}").as_str(),
                "set-option -p -t %1 @cockpit_resume_dir /w\\;",
                "run-shell -C #{@cockpit_layout_bump}",
                "set-option -p -t %1 @cockpit_dir /w\\;",
                "set-option -p -t %1 @cockpit_cwd /w\\; ; set-option -p -t %1 @cockpit_folder w\\;",
                "set-option -p -t %1 @cockpit_transcript /p/t.jsonl",
            ]
        );
    }

    #[test]
    fn the_same_id_writes_the_folder_only_when_it_moved() {
        let h = Had {
            cur: ID.into(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: true,
        };
        let at = |d: &str| Seen {
            sid: Some(ID.into()),
            dir: Some(d.into()),
            tp: None,
            launch: false,
        };
        assert!(calls("%1", &at("/w"), &h, true, &name).is_empty());
        assert_eq!(
            argv(&calls("%1", &at("/x"), &h, true, &name)),
            [
                "set-option -p -t %1 @cockpit_dir /x",
                "set-option -p -t %1 @cockpit_cwd /x ; set-option -p -t %1 @cockpit_folder x"
            ]
        );
    }

    /// The calls for one `session` payload of `ID` in `d`, with `rest` its event's keys, on a pane
    /// that holds `ID`, `d` its folder and a record of the folder before.
    fn same_id(d: &str, rest: &str) -> Vec<String> {
        let p = format!(r#"{{"session_id":"{ID}","cwd":"{d}",{rest}}}"#);
        let h = Had {
            cur: ID.into(),
            seen: d.into(),
            was: d.into(),
            rec: true,
        };
        argv(&calls("%1", &seen(p.as_bytes(), None, true), &h, true, &name))
    }

    /// #2077: `claude --resume <id>` in the pane that ran that session carries the id the pane
    /// holds, and so can `claude --session-id <id>`. A SessionStart that launched claude, `source`
    /// `resume` or `startup`, writes its folder, the one claude was started in, as
    /// @cockpit_resume_dir, then runs the bump: a pane that holds its id with no folder gets one.
    #[test]
    fn a_launch_of_the_id_the_pane_holds_saves_its_folder_then_the_bump() {
        let t = tmp("launch");
        let d = t.0.display().to_string();
        for source in ["resume", "startup"] {
            assert_eq!(
                same_id(&d, &format!(r#""hook_event_name":"SessionStart","source":"{source}""#)),
                [
                    format!("set-option -p -t %1 @cockpit_resume_dir {d}").as_str(),
                    "run-shell -C #{@cockpit_layout_bump}",
                ],
                "{source}"
            );
        }
    }

    /// #2077: the folder of any other hook with the id the pane holds follows the agent, so it is
    /// no start folder: SessionStart's `compact`, a prompt and a cd write none and run no bump. The
    /// prompt and the cd each carry a `source` that would count in a SessionStart: the event
    /// decides.
    #[test]
    fn a_compact_a_prompt_and_a_cd_of_the_id_the_pane_holds_save_no_start_folder() {
        let t = tmp("no-launch");
        let d = t.0.display().to_string();
        for rest in [
            r#""hook_event_name":"SessionStart","source":"compact""#,
            r#""hook_event_name":"UserPromptSubmit","source":"resume","prompt":"hi""#,
            r#""hook_event_name":"CwdChanged","source":"resume""#,
        ] {
            assert_eq!(same_id(&d, rest), Vec::<String>::new(), "{rest}");
        }
    }

    /// #2077: a launch whose folder or id the hook refuses writes no start folder and runs no
    /// bump. An id that is no session id saves no id, so its folder would sit beside the id of
    /// the session the pane held before.
    #[test]
    fn a_launch_with_no_usable_folder_or_id_saves_no_start_folder() {
        let t = tmp("launch-refused");
        let d = t.0.display().to_string();
        let launch = r#""hook_event_name":"SessionStart","source":"resume""#;
        assert_eq!(same_id(&format!("{d}/gone"), launch), Vec::<String>::new(), "a folder that is gone");
        let p = format!(r#"{{"session_id":"{}","cwd":"{d}",{launch}}}"#, &ID[1..]);
        let h = Had {
            cur: ID.into(),
            seen: d.clone(),
            was: d.clone(),
            rec: true,
        };
        assert_eq!(
            argv(&calls("%1", &seen(p.as_bytes(), None, true), &h, true, &name)),
            Vec::<String>::new(),
            "an id one digit short"
        );
    }

    /// #1624: `session-id` sees the id alone in a payload that also holds a folder and a
    /// transcript under the projects dir: [`calls`] writes whatever [`seen`] holds.
    #[test]
    fn session_id_sees_the_id_alone() {
        let t = tmp("session-id");
        std::fs::create_dir_all(t.0.join("projects/-p")).unwrap();
        let tp = t.0.join(format!("projects/-p/{ID}.jsonl"));
        std::fs::write(&tp, "").unwrap();
        let p = format!(r#"{{"session_id":"{ID}","transcript_path":"{}","cwd":"/"}}"#, tp.display());
        let all = seen(p.as_bytes(), Some(&t.0), true);
        assert_eq!((all.dir.as_deref(), all.tp.is_some()), (Some("/"), true), "session sees all three");
        assert_eq!(
            seen(p.as_bytes(), Some(&t.0), false),
            Seen {
                sid: Some(ID.into()),
                ..Seen::default()
            }
        );
    }

    /// review-gate's Stop: the id alone, with no folder and no record of one.
    #[test]
    fn session_id_saves_the_id_alone() {
        let s = Seen {
            sid: Some(ID.into()),
            ..Seen::default()
        };
        let h = Had {
            cur: String::new(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: false,
        };
        assert_eq!(
            argv(&calls("%1", &s, &h, false, &name)),
            [
                "set-option -pu -t %1 @cockpit_transcript",
                "set-option -pu -t %1 @cockpit_resume_dir",
                format!("set-option -p -t %1 @cockpit_session {ID}").as_str(),
                "run-shell -C #{@cockpit_layout_bump}",
            ]
        );
    }
}
