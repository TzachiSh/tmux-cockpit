//! Why a resume, a restart or an account switch that a person asked for did not happen, in two
//! texts (#3379): the exact reason, for the log and for a run by hand, and the sentence for the
//! person, with what to do next.
use crate::data::Act;

/// A refusal's two texts. A reader that has words of its own, as a layout restore's report or auto
/// mode's log line, takes [`Refused::why`] alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refused {
    /// names ids, paths and what tmux or the system said
    pub(crate) why: String,
    /// what did not happen, then the next step, in one line whatever a name or a path in it holds. A pane in it is its id, and cockpit-board puts the
    /// pane's label there, or the sentence has the agent's name and window itself.
    pub(crate) said: String,
    /// whether the sentence sends the person to the log for the reason
    logged: bool,
}

impl Refused {
    pub(crate) fn new(why: impl Into<String>, said: impl Into<String>) -> Refused {
        Refused {
            why: why.into(),
            said: crate::pick::clean(&said.into()),
            logged: false,
        }
    }

    /// One whose reason a person needs and the sentence has no room for: it ends with the log's path.
    pub(crate) fn see_log(why: impl Into<String>, said: impl Into<String>) -> Refused {
        Refused {
            logged: true,
            ..Refused::new(why, said)
        }
    }

    /// The same sentence, with `words` put around the reason.
    pub(crate) fn because(self, words: impl FnOnce(&str) -> String) -> Refused {
        Refused {
            why: words(&self.why),
            ..self
        }
    }

    /// Both on stderr for `cockpit-tui <verb>`: scripts/cockpit-board logs every line, in the log it
    /// names in COCKPIT_LOG, and shows the last. In a run by hand the reason stands right above, so
    /// no log is named.
    pub(crate) fn tell(&self, verb: &str) {
        crate::out::err_line(format_args!("cockpit-tui: {verb}: {}", self.why));
        crate::out::err_line(self.shown());
    }

    /// The sentence, with where the reason is when it has no room for it. The caller logs the reason.
    pub(crate) fn shown(&self) -> String {
        match std::env::var("COCKPIT_LOG").ok().filter(|l| self.logged && !l.is_empty()) {
            Some(log) => format!("{}. Why: {}", self.said, crate::store::home_path(&log)),
            None => self.said.clone(),
        }
    }

    /// `pane` is closed, or runs no claude.
    pub(crate) fn gone(pane: &str, why: impl Into<String>) -> Refused {
        Refused::new(why, format!("nothing done, {pane} is closed or its Claude has ended"))
    }

    pub(crate) fn accounts_unread(act: Act, why: impl Into<String>) -> Refused {
        Refused::see_log(why, format!("{}, the accounts can't be read", act.not()))
    }

    /// Whether subagents or background commands of `pane` run can't be told.
    pub(crate) fn maybe_busy(pane: &str, why: impl Into<String>) -> Refused {
        Refused::see_log(why, format!("{pane} may have work in the background"))
    }

    /// `pane` is not as it was when the key was pressed.
    pub(crate) fn changed(pane: &str, why: impl Into<String>) -> Refused {
        Refused::new(why, format!("{pane} changed meanwhile, so nothing was done. Look, then try again"))
    }

    /// `pane` began a turn after the key was pressed.
    pub(crate) fn works_again(pane: &str, why: impl Into<String>) -> Refused {
        Refused::new(why, format!("{pane} works again, so nothing was done. Try again when it is done"))
    }

    /// How the claude of `pane` was started can't be told, so it can't be started that way again.
    pub(crate) fn start_unknown(act: Act, pane: &str, why: impl Into<String>) -> Refused {
        let said = format!("{}, how {pane} was started isn't known. Restart it by hand", act.not());
        Refused::new(why, said)
    }

    /// Which program is in front in `pane` can't be told.
    pub(crate) fn front_unknown(act: Act, pane: &str, why: impl Into<String>) -> Refused {
        Refused::new(why, format!("{}, {pane} can't be read. Close it and start it by hand", act.not()))
    }

    pub(crate) fn no_answer(act: Act, why: impl Into<String>) -> Refused {
        Refused::new(why, format!("{}, tmux didn't answer. Try again", act.not()))
    }
}

/// The exact reason, for a line that puts its own words around it.
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl From<Refused> for String {
    fn from(r: Refused) -> String {
        r.why
    }
}
