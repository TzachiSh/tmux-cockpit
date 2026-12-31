//! What the question before a kill says: the same on the board (`x`), in the sessions (`^X`) and in the menu
//! (#3238). It names what closes, says what still runs there and what is lost, and never that a claude can be
//! resumed. What the yes is about is [`Ask::seen`]: each caller reads the target again at the yes, and kills only
//! while that is the same (#2978).
use crate::data::sessions::{Ends, Sess};
use crate::data::{self, Behind, State, WAITS_FOR_YOU, plural};
use crate::pick;
use crate::theme::Theme;

/// What a kill's question says when the agents it ends cannot be told.
const CANNOT_TELL: &str = "It may hold other agents, cockpit cannot tell.";
/// Before a question that is not the one the yes was to.
pub const CHANGED: &str = "This changed meanwhile: ";
/// Whether there is any is not checked.
pub const UNSENT: &str = "Any unsent text is lost.";
const STOPS: &str = "What runs in it stops.";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// The question is `verb`, `name` and a question mark. A status line cuts the name first.
    pub verb: &'static str,
    pub name: String,
    /// Where it is, or how many windows close with it.
    pub fact: String,
    /// What the one agent there does now, after its mark. Empty where [`Ask::ends`] counts them.
    does: String,
    /// What else closes, in sentences.
    ends: Vec<String>,
    pub lost: String,
    /// How many agents close, where it is more than one or a session's.
    least: String,
    /// The row of the yes.
    pub yes: String,
    pub seen: String,
}

impl Ask {
    pub fn title(&self) -> String {
        format!("{}{}?", self.verb, self.name)
    }

    /// The question's text: what stands first, then the rest after a new line.
    pub fn say(&self) -> String {
        let all = [&self.does].into_iter().filter(|s| !s.is_empty()).chain(&self.ends);
        all.map(String::as_str).collect::<Vec<_>>().join("\n")
    }

    /// What a status line can say after the question, the longest first: all that closes and what is lost, the
    /// agents' count or what cannot be told and the text that is lost, and the first of these alone.
    pub fn briefs(&self) -> [String; 3] {
        let ends = self.ends.iter().map(|s| if s.ends_with('.') { s.clone() } else { format!("{s}.") });
        let ends: Vec<String> = ends.collect();
        let text = if self.lost.ends_with(UNSENT) { UNSENT } else { &self.lost };
        let unsure = ends.iter().find(|s| *s == CANNOT_TELL).cloned();
        let least = unsure.unwrap_or_else(|| self.least.clone());
        let join = |all: &[&str]| all.iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
        let first = if least.is_empty() { text } else { &least };
        [join(&[&ends.join(" "), &self.lost]), join(&[&least, text]), first.to_string()]
    }
}

/// What is lost with `agents`, `running` of them at work.
fn lost(agents: usize, running: usize) -> String {
    let step = match (agents, running) {
        (0, _) => return String::new(),
        (_, 0) => "",
        (1, _) => "This step stops. ",
        (_, 1) => "Its step stops. ",
        _ => "Their steps stop. ",
    };
    format!("{step}{UNSENT}")
}

fn closes(agents: usize) -> String {
    format!("{} {}", plural(agents, "agent"), if agents == 1 { "closes" } else { "close" })
}

/// "4 agents close, ● 1 is running", `states` with a mark each and `how` with none.
fn count(th: &Theme, agents: usize, states: &[(State, usize, [&str; 2])], how: &[(usize, &str)]) -> String {
    let mut say = closes(agents);
    for (s, n, words) in states.iter().filter(|(_, n, _)| *n > 0) {
        say += &format!(", {} {n} {}", th.glyph(*s).0, words[usize::from(*n > 1)]);
    }
    for (n, how) in how.iter().filter(|(n, _)| *n > 0) {
        say += &format!(", {n} {} {how}", if *n == 1 { "is" } else { "are" });
    }
    say
}

/// What the agent `p` does now, after its mark, or its state.
pub fn doing(th: &Theme, p: &data::Pane) -> String {
    let does = Some(pick::clean(&crate::board::does(p))).filter(|d| !d.is_empty());
    format!(
        "{} {}",
        p.sign(th, crate::data::sessions::now()).0,
        does.unwrap_or_else(|| crate::board::pane_word(p).into())
    )
}

const RUNNING: [&str; 2] = ["is running", "are running"];

/// The agents that end with a pane besides the one in front.
fn behind(b: &Behind) -> Option<String> {
    let place = if b.front.is_some() { "behind it" } else { "in its shell" };
    Some(match &b.others[..] {
        [] => return None,
        [(name, false)] => format!("{name} runs in the background."),
        [(name, true)] => format!("{name} is stopped {place}."),
        more => {
            let names: Vec<&str> = more.iter().map(|(n, _)| n.as_str()).collect();
            format!("{} are {place}.", names.join(", "))
        }
    })
}

/// The question about pane `id`, and whether it holds no more than an idle shell, or a program that has ended.
/// `None` for a pane that is gone, `Err` why tmux could not say.
pub fn pane(id: &str) -> Result<Option<(Ask, bool)>, String> {
    let f = [
        "#{?#{E:@cockpit_own},own,#{E:@cockpit_panes}}",
        "#{pane_index}",
        "#{window_index}",
        "#{pane_floating_flag}",
        data::PANE_PID,
        "#{pane_tty}",
        "#{pane_current_command}",
        "#{session_name}",
    ]
    .join("\u{1f}");
    let l = data::tmux_said(&["display-message", "-p", "-t", id, &f]).map_err(|e| e.to_string())?;
    let f: Vec<&str> = l.trim_end_matches('\n').splitn(8, '\u{1f}').collect();
    let &[panes, index, win, floating, pid, tty, cmd, session] = &f[..] else {
        return Err("tmux gave no whole answer about the pane".into());
    };
    // a pane that is gone gives a line whose fields are empty
    if index.is_empty() {
        return Ok(None);
    }
    let read = data::agent_doing(id);
    let agent = read.as_ref().ok().and_then(Option::as_ref);
    let found = data::behind(pid, data::agentish(cmd), &mut None);
    let programs = data::programs(pid, tty);
    let untold = read.is_err() || found.is_err() || programs.is_err();
    // a tree that cannot be read names no program and is never idle, so the question comes
    let (programs, idle) = programs.unwrap_or_default();
    let idle = idle && floating == "1" && found.as_ref().is_ok_and(|b| *b == Behind::default());
    let (verb, name) = match (panes, agent) {
        // [x] on the panel ends that pane alone (#3062)
        ("own", _) => ("Close ", "the panel".to_string()),
        (_, Some(p)) => ("Kill ", p.called()),
        ("1", _) => ("Kill window ", win.into()),
        _ => ("Kill pane ", index.into()),
    };
    let mut a = Ask {
        verb,
        fact: if panes == "own" {
            String::new()
        } else {
            format!("{}:{win}", pick::clean(session))
        },
        yes: format!("{verb}{name}"),
        seen: format!("{verb}{name} {programs:?} {found:?} {untold}"),
        name,
        ..Default::default()
    };
    if panes == "own" {
        a.ends.push("Only the panel closes.".into());
        return Ok(Some((a, idle)));
    }
    let th = Theme::load();
    let b = found.as_ref().cloned().unwrap_or_default();
    // tmux still names a dead pane by the command it ran
    let lives = agent.filter(|p| !p.ended && pid != data::DEAD);
    let front = b.front.is_some() || lives.is_some() && b.others.is_empty();
    let agents = b.others.len() + usize::from(front);
    let running = usize::from(front && lives.is_some_and(data::Pane::works));
    match lives {
        Some(p) if agents == 1 && front => {
            a.does = doing(&th, p);
        }
        _ if agents == 1 && front => a.ends.push(format!("{} runs in it.", b.front.as_deref().unwrap_or("An agent"))),
        _ if agents > 1 => a.ends.push(count(&th, agents, &[(State::Running, running, RUNNING)], &[])),
        _ if agents == 0 && agent.is_some() && !untold => a.ends.push("Its agent has ended.".into()),
        _ => {}
    }
    a.ends.extend(behind(&b));
    if !programs.is_empty() {
        let also = if agents > 0 { "also " } else { "" };
        a.ends.push(format!("It {also}runs {}.", programs.join(", ")));
    }
    if untold {
        a.ends.push(CANNOT_TELL.into());
    }
    a.lost = lost(agents, running);
    if agents > 0 && read.is_err() {
        a.lost = format!("{STOPS} {UNSENT}");
    }
    if agents > 1 {
        a.least = closes(agents) + ".";
    }
    if agents == 0 && (untold || !programs.is_empty()) {
        a.lost = STOPS.into();
    }
    if a.does.is_empty() && a.ends.is_empty() {
        a.ends.push("Nothing runs in it.".into());
    }
    Ok(Some((a, idle)))
}

/// The question about a session called `name`, before what it ends is read.
pub fn session_named(name: &str) -> Ask {
    let name = pick::clean(name);
    Ask {
        verb: "Kill session ",
        yes: format!("Kill {name}"),
        name,
        ..Default::default()
    }
}

/// The question about session `s`, with which `e` ends. `elsewhere`: it is open on another terminal.
pub fn session(s: &Sess, e: &Ends, elsewhere: bool) -> Ask {
    let mut a = session_named(&s.name);
    // a pane that starts to wait does not change what the kill ends, and the windows that end are not counted
    // here, so one more of them asks nothing new
    a.seen = format!("{:?}", Ends { windows: 0, ..e.clone() });
    if elsewhere {
        a.ends.push("It is open on another terminal.".into());
    }
    if e.unlisted() {
        a.ends.insert(0, CANNOT_TELL.into());
        a.lost = STOPS.into();
        return a;
    }
    if e.windows > 0 {
        a.fact = plural(e.windows, "window");
    }
    let of = |n: fn(&crate::data::sessions::Win) -> usize| s.wins.iter().filter(|w| !w.kept).map(n).sum::<usize>().min(e.agents);
    let running = of(|w| w.running);
    let states = [
        (State::NeedsInput, of(|w| w.waiting), [WAITS_FOR_YOU; 2]),
        (State::Running, running, RUNNING),
    ];
    let how = [(e.stopped, "stopped"), (e.background, "in the background")];
    let first = match e.agents {
        0 if e.kept > 0 => "No agent closes.".into(),
        0 if e.unsure => "No agents seen in it.".into(),
        0 => "No agents in it.".into(),
        n => count(&Theme::load(), n, &states, &how),
    };
    a.ends.insert(0, first);
    if e.unsure {
        a.ends.push(CANNOT_TELL.into());
    }
    if e.kept > 0 {
        let stay = if e.kept == 1 { "stays" } else { "stay" };
        a.ends.push(format!("{} {stay} open in another session.", plural(e.kept, "window")));
    }
    a.lost = lost(e.agents, running);
    if e.agents > 0 {
        a.least = closes(e.agents) + ".";
    }
    if e.agents == 0 && e.windows > 0 {
        a.lost = STOPS.into();
    }
    a
}
