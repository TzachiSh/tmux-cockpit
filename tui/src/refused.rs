//! Why a resume, a restart or an account switch that a person asked for did not happen, in two
//! texts (#3379): the exact reason, for the log and for a run by hand, and the sentence for the
//! person, with what to do next.

/// A refusal's two texts. A reader that has words of its own, as a layout restore's report or auto
/// mode's log line, takes [`Refused::why`] alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refused {
    /// names ids, paths and what tmux or the system said
    pub(crate) why: String,
    /// what did not happen, then the next step. A pane in it is its id, and cockpit-board puts the
    /// pane's label there.
    pub(crate) said: String,
}

impl Refused {
    pub(crate) fn new(why: impl Into<String>, said: impl Into<String>) -> Refused {
        Refused {
            why: why.into(),
            said: said.into(),
        }
    }

    /// Both on stderr for `cockpit-tui <verb>`: scripts/cockpit-board logs every line and shows the last.
    pub(crate) fn tell(&self, verb: &str) {
        crate::out::err_line(format_args!("cockpit-tui: {verb}: {}", self.why));
        crate::out::err_line(&self.said);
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
