//! `cockpit-tui used %N` (#3238): the skills and MCP servers that the session of a pane used, on
//! `pick`'s screen. The menu's row opens it. The rows are the lines of the used plugin's file
//! ([`used::list`]), in the order of first use. It only shows: Enter does nothing.
use crate::chrome::{self, Input, Taps};
use crate::hook::plugin::{self, Switch};
use crate::hook::plugins::used::{self, Use};
use crate::layout::age;
use crate::pick::{self, Look, Outcome, Pick, Row};
use crate::theme::{Glyphs, Theme};
use crate::{backend, board, data, out, store};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// The columns of a row's kind: "skill" and a space.
const KIND_W: usize = 6;

/// What a pane's session used, and what a reader has to know of it.
struct Read {
    uses: Result<Vec<Use>, String>,
    /// The session ended, and the pane may run another program.
    ended: bool,
    /// Why no new name is noted: the plugin's switch is not on.
    stopped: Option<String>,
}

struct View {
    pick: Pick,
    uses: Vec<Use>,
    now: u64,
    /// What stands above the rows.
    note: String,
    /// What an empty list says.
    empty: String,
}

impl View {
    /// `read` is `None` for a pane that names no session.
    fn new(read: Option<Read>, now: u64, g: &Glyphs) -> Self {
        let (mut note, mut empty) = (Vec::new(), String::new());
        let mut uses = Vec::new();
        match read {
            None => empty.push_str("No Claude Code session has started in this pane with cockpit's hooks."),
            Some(r) => {
                if r.ended {
                    note.push("Claude Code has ended in this pane.".to_string());
                }
                match r.uses {
                    Err(why) => empty = format!("The list can't be read: {why}"),
                    Ok(u) => {
                        uses = u;
                        empty.push_str("Cockpit has noted no skill and no MCP server for this session.");
                    }
                }
                note.extend(r.stopped.map(|why| format!("No new ones are noted: {why}.")));
            }
        }
        let row = |u: &Use| Row {
            key: Vec::new(),
            text: format!("{} {}", u.kind, u.name),
        };
        let opts = pick::Opts {
            title: "Skills and MCP servers".into(),
            fact: String::new(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(uses.iter().map(row).collect(), &opts, None);
        pick.help_len = help(g).len();
        let note = note.join(" ");
        Self {
            pick,
            uses,
            now,
            note,
            empty,
        }
    }

    /// Wraps the note to the screen and keeps the lit row on it.
    fn fit(&mut self, area: Rect) {
        let w = usize::from(self.pick.frame(area).body.width).max(1);
        self.pick.header = if self.note.is_empty() {
            String::new()
        } else {
            chrome::wrap(&self.note, w).join("\n")
        };
        self.pick.clamp(area);
    }

    fn line(&self, i: usize, lit: bool, w: usize, th: &Theme) -> Line<'static> {
        let u = &self.uses[i];
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let who = if u.by == "you" { "you" } else { "Claude" };
        let end = format!("{who} {} {}", th.g.dot, age(self.now.saturating_sub(u.at)));
        let room = w.saturating_sub(KIND_W + end.width() + 1);
        let name = th.g.trunc_middle(&u.name, room);
        let pad = " ".repeat(room.saturating_sub(name.width()) + 1);
        let name_style = if lit { value.add_modifier(Modifier::BOLD) } else { value };
        Line::from(vec![
            Span::styled(format!("{:<KIND_W$}", u.kind), meta),
            Span::styled(name, name_style),
            Span::raw(pad),
            Span::styled(end, meta),
        ])
    }
}

fn hints(g: &Glyphs) -> Vec<(String, String)> {
    chrome::pairs(&[(g.key_updown, "move"), ("F1", "keys"), ("esc", "close")])
}

fn help(g: &Glyphs) -> Vec<(String, String)> {
    chrome::pairs(&[
        ("", "the list"),
        ("Claude", "Claude called it first"),
        ("you", "you typed it first"),
        ("2h", "since its first use"),
        ("", "search"),
        ("any key", "adds to the search"),
        (g.key_bksp, "delete a letter"),
        ("^U", "clear the search"),
        ("", "move"),
        (g.key_updown, "one row, as ^N ^P"),
        ("PgUp PgDn", "one page"),
        ("Home End", "the first / the last row"),
        ("click wheel", "select a row / scroll"),
        ("", "leave"),
        ("esc ^C", "close"),
        ("F1", "this help"),
    ])
}

fn draw(f: &mut Frame, area: Rect, v: &View, th: &Theme) -> chrome::Drawn {
    let row = |i: usize, lit: bool, w: usize| v.line(i, lit, w, th);
    let look = Look {
        hints: Some(hints(&th.g)),
        help: Some(help(&th.g)),
        row: Some(&row),
        empty: v.uses.is_empty().then(|| v.empty.clone()),
    };
    pick::render_with(f, area, &v.pick, th, &look)
}

/// The pane's session and whether it runs, and the plugin's switch.
const FIELDS: &str = "#{@cockpit_session}\u{1f}#{pane_current_command}\u{1f}#{@panestate}\u{1f}#{@cockpit_claude_pid}\u{1f}\
    #{@cockpit_agent_cmd}\u{1f}#{pane_pid}\u{1f}#{@cockpit_plugin_used}";

/// What the session of `pane` used, `None` when the pane names no session.
fn read(pane: &str) -> Result<Option<Read>, String> {
    let said = crate::layout::pane_read("used read", pane, FIELDS)?.ok_or_else(|| format!("pane {pane} is gone"))?;
    let f: Vec<&str> = said.split('\u{1f}').collect();
    let [sid, cmd, state, mark, stored, pid, switch] = f[..] else {
        return Err(format!("tmux's answer on pane {pane} does not hold 7 fields"));
    };
    if sid.is_empty() {
        return Ok(None);
    }
    if !board::is_session_id(sid) {
        return Err(format!("@cockpit_session of {pane} is no session id"));
    }
    // the hooks name the session's own process, which a wrapper or a sandbox hides from `cmd`
    let live = !mark.is_empty() && !data::agents::claude_ended(mark, stored, pid);
    let runs = data::session_runs(cmd, state, live, live, sid) && (live || mark.is_empty());
    let stopped = match plugin::switch("used", switch) {
        Ok(Switch::On) => None,
        Ok(s) => Some(format!("{} is {}", plugin::option("used"), s.name())),
        Err(why) => Some(why),
    };
    let var = |k: &str| std::env::var(k).ok();
    let root = store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())
        .ok_or("no state folder: neither XDG_STATE_HOME nor HOME is an absolute path")?;
    Ok(Some(Read {
        uses: used::list(&root, sid),
        ended: !runs,
        stopped,
    }))
}

/// Exit 0 when it is closed, 1 when the session cannot be read or the terminal fails, 2 for a bad
/// argument or no terminal.
pub fn main(args: &[String]) -> i32 {
    let [pane] = args else {
        out::err_line("cockpit-tui: used needs one pane id like %3");
        return 2;
    };
    if !board::is_pane_id(pane) {
        out::err_line("cockpit-tui: used needs one pane id like %3");
        return 2;
    }
    let read = match read(pane) {
        Ok(u) => u,
        Err(why) => {
            out::err_line(format_args!("cockpit-tui: used: {why}"));
            return 1;
        }
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let th = Theme::load();
    let mut v = View::new(read, now, &th.g);
    let mut term = match pick::open_screen("used") {
        Ok(t) => t,
        Err(c) => return c,
    };
    let mut taps = Taps::default();
    let code = loop {
        let area = pick::screen(&term);
        v.fit(area);
        if taps.draw(&mut term, |f| draw(f, f.area(), &v, &th)).is_err() {
            break 1;
        }
        match taps.next(None) {
            Ok(Some(Input::Key(k))) => {
                if v.pick.key(k, pick::screen(&term)) == Outcome::Cancel {
                    break 0;
                }
            }
            // it only shows, so a second tap chooses nothing
            Ok(Some(Input::Row(i))) => _ = v.pick.tap(i),
            Ok(Some(Input::Mouse(m))) => v.pick.wheel(m, pick::screen(&term)),
            Ok(_) => {}
            Err(_) => break 1,
        }
    };
    drop(term);
    backend::restore(backend::Screen::Tty, false);
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn the_list_has_each_skill_and_server_once_in_the_order_of_first_use() {
        let dir = std::env::temp_dir().join(format!("cockpit-used-list-{}", std::process::id()));
        let used = dir.join("used");
        std::fs::create_dir_all(&used).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(&used, mode).unwrap();
        let sid = "11111111-2222-3333-4444-555555555555";
        let held = "40\tskill\tclaude\tunslop\n70\tmcp\tclaude\texa\n80\tskill\tyou\tdeploy\n90\tskill\tclaude\tunslop\n";
        std::fs::write(used.join(sid), held).unwrap();
        let read = Read {
            uses: used::list(&dir, sid),
            ended: true,
            stopped: Some("it is off".into()),
        };
        let mut v = View::new(Some(read), 100, &Glyphs::unicode());
        v.fit(Rect::new(0, 0, 44, 12));
        std::fs::remove_dir_all(&dir).unwrap();
        let mut term = Terminal::new(TestBackend::new(44, 12)).unwrap();
        term.draw(|f| _ = draw(f, f.area(), &v, &Theme::fixed())).unwrap();
        let shown = term.backend().to_string();
        let rows: Vec<Vec<&str>> = shown
            .lines()
            .map(|l| l.trim_matches('"').split_whitespace().collect())
            .filter(|r: &Vec<&str>| r.contains(&"·"))
            .collect();
        let want = [
            vec!["▎skill", "unslop", "Claude", "·", "1m"],
            vec!["mcp", "exa", "Claude", "·", "30s"],
            vec!["skill", "deploy", "you", "·", "20s"],
        ];
        assert_eq!(rows, want, "{shown}");
        assert!(shown.contains("Claude Code has ended in this pane."), "{shown}");
        assert!(shown.contains("it is off."), "{shown}");
        // a folder others can read is not taken for a session that used nothing
        let v = View::new(
            Some(Read {
                uses: Err("it has mode 755".into()),
                ended: false,
                stopped: None,
            }),
            100,
            &Glyphs::unicode(),
        );
        assert_eq!(v.empty, "The list can't be read: it has mode 755");
    }
}
