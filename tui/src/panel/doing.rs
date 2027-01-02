//! What the agent of the panel's pane does (#3312), for `/doing`. It is the board's own read of the agents, on a thread of
//! its own, so a slow tmux holds up no key. The thread reads again each second while this is held, and ends with it.
use crate::data::{self, Pane, Reads, agents};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

/// How long after one read the next one starts.
const AGAIN: Duration = Duration::from_secs(1);

/// The agent, `None` for a pane that has none, or why nobody can say.
pub type Told = Result<Option<Box<Pane>>, String>;

pub struct Doing {
    reads: Receiver<Told>,
    /// Nothing is sent: the thread ends once this is dropped.
    _held: Sender<()>,
    /// No read waits for claude's list of its sessions, which comes in for a later one.
    _agents: agents::Background,
    told: Option<Told>,
}

impl Doing {
    pub fn of(pane: &str) -> Doing {
        let ((tx, reads), (held, ends)) = (channel(), channel::<()>());
        let (pane, agents) = (pane.to_string(), agents::Background::start());
        std::thread::spawn(move || {
            while tx.send(read(&pane)).is_ok() {
                // the commands whose start the read did not find, for the next one
                data::tasks::start();
                if ends.recv_timeout(AGAIN) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Doing {
            reads,
            _held: held,
            _agents: agents,
            told: None,
        }
    }

    /// Takes the newest read. Never waits.
    pub fn poll(&mut self) {
        loop {
            match self.reads.try_recv() {
                Ok(t) => self.told = Some(t),
                Err(TryRecvError::Empty) => return,
                // what stands there would look as if it were so now
                Err(TryRecvError::Disconnected) => return self.told = Some(Err("the read of the agents ended".into())),
            }
        }
    }

    /// `None` before the first read is in.
    pub fn told(&self) -> Option<&Told> {
        self.told.as_ref()
    }
}

fn read(pane: &str) -> Told {
    let fleet = data::list_fleet(Duration::ZERO, Reads { subs: true, said: true }).map_err(|e| e.to_string())?;
    Ok(fleet.panes.into_iter().find(|p| p.id == pane).map(Box::new))
}
