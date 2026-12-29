//! `cockpit-tui used %N` (#3238): the skills and MCP servers that the session of a pane used, on
//! `pick`'s screen. The menu's row opens it. The rows are the lines of the used plugin's file
//! ([`used::list`]), in the order of first use. It only shows: Enter does nothing.
use crate::hook::plugins::used::{self, Use};
use crate::layout::age;
use crate::pick::{self, Look, Outcome, Pick, Row};
use crate::theme::{Glyphs, Theme};
use crate::{backend, board, chrome, data, out, store};
use crossterm::event::{self, Event, KeyEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// The columns of a row's kind: "skill" and a space.
const KIND_W: usize = 6;

struct View {
    pick: Pick,
    uses: Vec<Use>,
    now: u64,
    /// What an empty list says.
    empty: &'static str,
}

impl View {
    /// `uses` is `None` for a pane that names no session.
    fn new(uses: Option<Vec<Use>>, now: u64, g: &Glyphs) -> Self {
        let empty = match uses {
            None => "This pane has no Claude Code session that cockpit knows. It knows one after its first prompt.",
            Some(_) => "This session used no skill and no MCP server yet.",
        };
        let uses = uses.unwrap_or_default();
        let row = |u: &Use| Row {
            key: Vec::new(),
            text: format!("{} {}", u.kind, u.name),
        };
        let opts = pick::Opts {
            title: "Skills and MCP servers".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(uses.iter().map(row).collect(), &opts, None);
        pick.help_len = help(g).len();
        Self { pick, uses, now, empty }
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

fn draw(f: &mut Frame, area: Rect, v: &View, th: &Theme) {
    let row = |i: usize, lit: bool, w: usize| v.line(i, lit, w, th);
    let look = Look {
        hints: Some(hints(&th.g)),
        help: Some(help(&th.g)),
        row: Some(&row),
        empty: v.uses.is_empty().then(|| v.empty.to_string()),
    };
    pick::render_with(f, area, &v.pick, th, &look);
}

/// What the session of `pane` used, `None` when the pane names no session.
fn uses(pane: &str) -> Result<Option<Vec<Use>>, String> {
    let said = data::tmux_said(&["display-message", "-p", "-t", pane, "#{@cockpit_session}"]).map_err(|e| e.to_string())?;
    let sid = said.trim_end();
    if sid.is_empty() {
        return Ok(None);
    }
    if !board::is_session_id(sid) {
        return Err(format!("@cockpit_session of {pane} is no session id"));
    }
    let var = |k: &str| std::env::var(k).ok();
    let root = store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())
        .ok_or("no state folder: neither XDG_STATE_HOME nor HOME is an absolute path")?;
    Ok(Some(used::list(&root, sid)))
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
    let read = match uses(pane) {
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
    let code = loop {
        let area = pick::screen(&term);
        v.pick.clamp(area);
        if term.draw(|f| draw(f, f.area(), &v, &th)).is_err() {
            break 1;
        }
        match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => {
                if v.pick.key(k, pick::screen(&term)) == Outcome::Cancel {
                    break 0;
                }
            }
            Ok(Event::Mouse(m)) => v.pick.mouse(m, pick::screen(&term)),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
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
        let v = View::new(Some(used::list(&dir, sid)), 100, &Glyphs::unicode());
        std::fs::remove_dir_all(&dir).unwrap();
        let mut term = Terminal::new(TestBackend::new(44, 12)).unwrap();
        term.draw(|f| draw(f, f.area(), &v, &Theme::fixed())).unwrap();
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
    }
}
