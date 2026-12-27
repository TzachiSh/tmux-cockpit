//! The transcript reader's session id: one that is a glob or a path finds no file.
use cockpit_tui::data::transcript::file;
use std::path::PathBuf;

mod fake;

/// A HOME with two project dirs and a tmux shim whose @cockpit_session is `sid`. HOME, PATH
/// and COCKPIT_TMUX are process-global while tests run on threads: it holds fake's lock.
struct Rig {
    dir: PathBuf,
    old: Vec<(&'static str, Option<String>)>,
    held: fake::EnvHeld,
}

impl Rig {
    fn new(tag: &str, sid: &str, pane_pid: u32) -> Rig {
        let lock = fake::env_lock();
        let dir = std::env::temp_dir().join(format!("cockpit-tr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for p in ["a-proj", "b-proj", "bin"] {
            std::fs::create_dir_all(dir.join(".claude/projects").join(p)).unwrap();
        }
        let bin = dir.join(".claude/projects/bin");
        let exec = |name: &str, body: String| fake::write_exec(&bin.join(name), &body);
        fake::stub_tmux(
            &bin.join("tmux"),
            &format!("case \"$1\" in show-option) printf '%s\\n' '{sid}' ;; display-message) echo {pane_pid} ;; esac\n"),
        );
        exec(
            "claude",
            format!(
                "#!/bin/sh\necho '[{{\"pid\":1,\"sessionId\":\"sid-aaa\"}},{{\"pid\":{},\"sessionId\":\"sid-bbb\"}}]'\n",
                std::process::id()
            ),
        );
        let b = bin.display().to_string();
        let vars = [
            ("HOME", dir.display().to_string()),
            ("COCKPIT_TMUX", format!("{b}/tmux")),
            ("PATH", format!("{b}:{}", std::env::var("PATH").unwrap_or_default())),
        ];
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: fake's environment lock is held for the whole lifetime of this rig.
            unsafe { fake::set_var(&lock, k, v) };
        }
        fake::assert_claude_is_the_rigs(&dir);
        Rig { dir, old, held: lock }
    }

    fn session(&self, proj: &str, sid: &str) -> PathBuf {
        let p = self.dir.join(".claude/projects").join(proj).join(format!("{sid}.jsonl"));
        std::fs::write(&p, "").unwrap();
        p
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        for (k, v) in &self.old {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(&self.held, k, v),
                    None => fake::remove_var(&self.held, k),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn file_refuses_a_session_id_that_is_a_glob_or_a_path() {
    for sid in ["sid-*", "../outside", "a b"] {
        let r = Rig::new("glob", sid, 0);
        r.session("a-proj", "sid-aaa");
        std::fs::write(r.dir.join(".claude/projects/outside.jsonl"), "").unwrap();
        assert_eq!(file("%1", ""), Ok(None), "{sid}");
    }
}
