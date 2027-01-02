//! What the agents do, for `/doing` (#3312) and `/waiting` (#3313). It is the board's own read of them, on a thread of its own,
//! so a slow tmux holds up no key. The thread reads again each second while this is held, and ends with it.
use crate::data::{self, Pane, Reads, agents::Background};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

/// How long after one read the next one starts.
const AGAIN: Duration = Duration::from_secs(1);

/// All agents, or why nobody can say.
pub type Told = Result<Vec<Pane>, String>;

pub struct Agents {
    reads: Receiver<Told>,
    /// Nothing is sent: the thread ends once this is dropped.
    _held: Sender<()>,
    /// No read waits for claude's list of its sessions, which comes in for a later one.
    _agents: Background,
    told: Option<Told>,
}

impl Agents {
    pub fn start() -> Agents {
        let ((tx, reads), (held, ends)) = (channel(), channel::<()>());
        let agents = Background::start();
        std::thread::spawn(move || {
            while tx.send(read()).is_ok() {
                // the commands whose start the read did not find, for the next one
                data::tasks::start();
                if ends.recv_timeout(AGAIN) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Agents {
            reads,
            _held: held,
            _agents: agents,
            told: None,
        }
    }

    /// Takes the newest read, and says whether there was one. Never waits.
    pub fn poll(&mut self) -> bool {
        let mut new = false;
        loop {
            self.told = Some(match self.reads.try_recv() {
                Ok(t) => t,
                // what stands there would look as if it were so now
                Err(TryRecvError::Disconnected) if !self.told.as_ref().is_some_and(Result::is_err) => {
                    Err("the read of the agents ended".into())
                }
                Err(_) => return new,
            });
            new = true;
        }
    }

    /// `None` before the first read is in.
    pub fn told(&self) -> Option<&Told> {
        self.told.as_ref()
    }
}

fn read() -> Told {
    let fleet = data::list_fleet(Duration::ZERO, Reads { subs: true, said: true }).map_err(|e| e.to_string())?;
    Ok(fleet.panes)
}
