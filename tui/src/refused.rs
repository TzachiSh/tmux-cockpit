//! Why a resume, a restart or an account switch that a person asked for did not happen, in two
//! texts (#3379): the exact reason, for the log and for a run by hand, and the sentence for the
//! person, with what to do next.

/// A refusal's two texts. A reader that has words of its own, as a layout restore's report or auto
/// mode's log line, takes [`Refused::why`] alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refused {
    /// names ids, paths and what tmux or the system said
    pub(crate) why: String,
    /// what did not happen, then the next step, in one line whatever a name or a path in it holds. A pane in it is its id, and cockpit-board puts the
    /// pane's label there.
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
        match std::env::var("COCKPIT_LOG").ok().filter(|l| self.logged && !l.is_empty()) {
            Some(log) => crate::out::err_line(format_args!("{}. Why: {}", self.said, crate::store::home_path(&log))),
            None => crate::out::err_line(&self.said),
        }
    }
}

/// The exact reason, for a line that puts its own words around it.
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// Stands in for the reasons data.rs gives as text, whose sentences are not written yet.
impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused::new(why.clone(), why)
    }
}

impl From<Refused> for String {
    fn from(r: Refused) -> String {
        r.why
    }
}
