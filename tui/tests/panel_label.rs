//! #1407: the panel's header and confirm name the pane by its label, `session:window ·
//! title`, never its id, on a real tmux, a private `-L` server, never the user's. One test,
//! as it sets COCKPIT_TMUX.
mod fake;

use cockpit_tui::panel::app::{App, View};
use cockpit_tui::panel::capture::capture;
use cockpit_tui::panel::view::render;
use cockpit_tui::theme::Theme;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::path::PathBuf;
use std::process::Command;

struct Rig {
    sock: String,
    dir: PathBuf,
    /// killed with its socket before the folder goes
    server: fake::Server,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").args(["-L", &self.sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }
}

fn frame(a: &App) -> String {
    let mut t = Terminal::new(TestBackend::new(80, 20)).unwrap();
    t.draw(|f| {
        render(f, f.area(), a, &Theme::fixed(), 0);
    })
    .unwrap();
    t.backend().to_string()
}

/// Rows: a shell the board does not count, in a window named `notes`, whose program titled it
/// by `select-pane -T` and which keeps the `@cockpit_title` of a session that ended in it,
/// opened in the panel: its header and its send question name it `t:1 · notes`, by its window
/// as its tab does (#2116), and neither holds its id or either title.
#[test]
fn the_header_and_the_confirm_name_the_pane_by_its_label() {
    fake::fixed_env();
    let sock = format!("cockpit-panellabel-{}", std::process::id());
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&sock);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // built first, so a start that fails or panics still removes the folder
    let mut r = Rig {
        server: fake::Server::new(&sock),
        sock,
        dir: dir.canonicalize().unwrap(),
    };
    let first = r.dir.display().to_string();
    if !r.server.start(|c| {
        c.args(["new-session", "-d", "-s", "t", "-c", &first, "sleep 300"]);
    }) {
        eprintln!("SKIP: no tmux");
        return;
    }
    // SAFETY: the one test of this binary, so no other thread reads the env.
    unsafe { fake::set_var(&fake::env_lock(), "COCKPIT_TMUX", format!("tmux -L {}", r.sock)) };
    // #2116: the plugin's shared formats, the real file, loaded without the bar: the board reads an
    // agent's name off them, and this shell keeps its window's name under them
    r.tmux(&["set", "-g", "@cockpit_statusbar", "off"]);
    r.tmux(&["source-file", concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/lib/statusbar.conf")]);
    let pane = r.tmux(&[
        "new-window",
        "-d",
        "-n",
        "notes",
        "-P",
        "-F",
        "#{pane_id}",
        "-c",
        &first,
        "sleep 300",
    ]);
    r.tmux(&["select-pane", "-t", &pane, "-T", "fix the tests"]);
    r.tmux(&["set-option", "-p", "-t", &pane, "@cockpit_title", "an old session"]);
    let cap = capture(&pane).expect("the live pane read as gone");
    let mut a = App::new(&pane, cap);
    let top = frame(&a).lines().next().unwrap_or_default().to_string();
    assert!(top.contains(" panel · t:1 · notes "), "{top}");
    assert!(
        !top.contains(&pane) && !top.contains("fix the tests") && !top.contains("an old session"),
        "{top}"
    );
    a.view = View::Confirm {
        text: "ls".into(),
        send: true,
        warn: vec![],
        back: Box::new(View::Compose),
        scroll: 0,
    };
    let f = frame(&a);
    assert!(f.contains("send this to t:1 · notes ("), "{f}");
    assert!(
        !f.contains(&pane) && !f.contains("fix the tests") && !f.contains("an old session"),
        "{f}"
    );
}
