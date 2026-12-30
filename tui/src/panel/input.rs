//! The panel's keys, read on a thread of their own (#3219). A slow draw or a slow disk then changes neither
//! when a key came nor what came with it. The thread says "up to this moment, this came", also when it was
//! nothing, and the loop takes only that word for it, never its own look at the clock.
use super::view::NEAR_MS;
use crate::backend::{read, wake_unread};
use crate::buttons::Wait;
use crossterm::event::{Event, poll};
use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

/// How often the thread says that nothing came, while the loop waits for that.
const TICK_MS: u64 = 50;
/// When its last look is longer ago, the thread was stopped, and no one knows when a key it finds came.
const LATE_MS: u64 = 80;
/// A look with no one waiting for word of nothing.
const REST: Duration = Duration::from_secs(3600);

/// What the thread says: `all` came since its last word, and nothing else did, up to `at`.
struct Word {
    at: u64,
    /// `all` came at `at`, and not at some time before it.
    sure: bool,
    all: Vec<Event>,
}

/// What came and is not handled yet.
pub struct Input {
    from: Receiver<io::Result<Word>>,
    next: VecDeque<(u64, bool, Event)>,
    /// Up to when it is known what came.
    upto: u64,
    /// How many words with an event in them were taken.
    took: u64,
    /// The thread is silent while this is how many of those it sent.
    rest: Arc<AtomicU64>,
}

impl Input {
    /// Starts the thread, on the loop's clock `ms`. What came before this returns has a time before it. No one
    /// else may read the terminal, or ask it something, until [`Input::end`]. It must end before the terminal's
    /// modes are put back, as [`wake_unread`] sets them too.
    pub fn start(ms: impl Fn() -> u64 + Send + 'static) -> (Self, JoinHandle<()>) {
        let (to, from) = channel();
        let mut input = Self::new(from);
        let rest = input.rest.clone();
        let thread = std::thread::spawn(move || says(ms, &to, &rest));
        // an error is the thread's last word, so the next one asked for says that it is gone
        let _ = input.hear();
        (input, thread)
    }

    fn new(from: Receiver<io::Result<Word>>) -> Self {
        Self {
            from,
            next: VecDeque::new(),
            upto: 0,
            took: 0,
            rest: Arc::new(AtomicU64::new(u64::MAX)),
        }
    }

    fn hear(&mut self) -> io::Result<()> {
        let gone = |_| io::Error::other("nothing reads the terminal");
        let Word { at, sure, all } = self.from.recv().map_err(gone)??;
        self.upto = at;
        self.took += u64::from(!all.is_empty());
        self.next.extend(all.into_iter().map(|e| (at, sure, e)));
        Ok(())
    }

    /// Ends the thread, before the terminal's modes are put back. What is typed from here on is the next program's.
    pub fn end(self, thread: JoinHandle<()>) {
        drop(self);
        // SAFETY: crossterm handles this signal, and wakes the reader by it
        unsafe { libc::raise(libc::SIGWINCH) };
        let _ = thread.join();
    }

    /// The next event and when it came, or `None` when `wait` changed, or at `tick`.
    pub fn next<S: PartialEq>(&mut self, wait: &mut Wait<S>, tick: Option<u64>) -> io::Result<Option<(u64, Event)>> {
        while self.next.is_empty() {
            if wait.looks_for(self.upto) == Some(0) {
                wait.no_input(self.upto, false);
                return Ok(None);
            }
            if tick.is_some_and(|at| self.upto >= at) {
                return Ok(None);
            }
            // the one place where the loop can do without word of nothing: all that came is handled and
            // drawn, and it left no wait and no call out
            if tick.is_none() && wait.looks_for(self.upto).is_none() {
                self.rest.store(self.took, Ordering::SeqCst);
            }
            self.hear()?;
        }
        let Some((at, sure, e)) = self.next.pop_front() else {
            return Ok(None);
        };
        if sure {
            // all that came before it is handled
            wait.no_input(at, false);
        }
        Ok(Some((at, e)))
    }

    /// Whether another key came less than [`NEAR_MS`] after the one of `at`.
    pub fn more(&mut self, at: u64) -> io::Result<bool> {
        let end = at + NEAR_MS;
        loop {
            if let Some((next, ..)) = self.next.iter().find(|(.., e)| matches!(e, Event::Key(_))) {
                return Ok(*next < end);
            }
            if self.upto >= end {
                return Ok(false);
            }
            self.hear()?;
        }
    }
}

/// The thread. It ends when the loop is gone, or with an error as its last word.
fn says(ms: impl Fn() -> u64, to: &Sender<io::Result<Word>>, rest: &AtomicU64) {
    let (mut sent, mut last, mut wait) = (0, ms(), 0);
    loop {
        let look = if rest.load(Ordering::SeqCst) == sent {
            REST
        } else {
            Duration::from_millis(wait)
        };
        let word = poll(look).and_then(|some| {
            let (at, mut all) = (ms(), vec![]);
            if some {
                all.push(read()?);
                while poll(Duration::ZERO)? || wake_unread() && poll(Duration::ZERO)? {
                    all.push(read()?);
                }
            } else if wake_unread() {
                // it came after that look, or crossterm left it behind
                return Ok(None);
            }
            let sure = at < std::mem::replace(&mut last, at) + LATE_MS;
            Ok(Some(Word { at, sure, all }))
        });
        let word = match word {
            Ok(None) => continue,
            Ok(Some(word)) => Ok(word),
            Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => continue,
            Err(e) => Err(e),
        };
        let some = word.as_ref().is_ok_and(|w| !w.all.is_empty());
        // the loop asks soon whether another key came right after
        (sent, wait) = (sent + u64::from(some), if some { NEAR_MS } else { TICK_MS });
        let end = word.is_err();
        if to.send(word).is_err() || end {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::view::{Came, Pace};
    use super::*;
    use crossterm::event::KeyCode;

    /// #3219: how a key came is told by when it came, however late the loop handles it, and an Enter that came
    /// too soon after a screen is known by the thread's word alone.
    #[test]
    fn a_key_is_judged_by_when_it_came() {
        let key = |c| Event::Key(KeyCode::Char(c).into());
        let enter = || Event::Key(KeyCode::Enter.into());
        let (to, from) = channel();
        let word = |at, sure, all| to.send(Ok(Word { at, sure, all })).unwrap();
        let mut input = Input::new(from);
        let mut wait = Wait::<u8>::default();
        // all of it waits before the loop looks at any, as behind a slow disk
        word(1, true, vec![key('y')]); // the first key of all
        word(12, true, vec![]);
        word(60, true, vec![key('a')]); // a fast typist
        word(71, true, vec![]);
        word(120, true, vec![enter()]);
        word(131, true, vec![]);
        word(500, true, vec![key('l'), enter()]); // a paste with no marks
        word(505, true, vec![key('m')]); // and the rest of it, split on its way
        word(516, true, vec![]);
        word(600, true, vec![enter()]);
        word(611, true, vec![]);
        let (mut pace, mut got) = (Pace::default(), vec![]);
        while got.len() < 7 {
            let Some((at, Event::Key(k))) = input.next(&mut wait, None).unwrap() else {
                panic!()
            };
            let more = input.more(at).unwrap();
            got.push(pace.came(k.code, at, more));
        }
        let (alone, first, after) = (Came::Alone, Came::First, Came::After);
        assert_eq!(got, [alone, alone, alone, first, after, after, after]);

        // a screen drawn at 1000: `quiet` is up to when nothing came, then an Enter
        let mut takes = |start: u64, quiet: u64, at: u64, sure| {
            wait.frame(start as u8, start, 0);
            word(quiet, true, vec![]);
            word(at, sure, vec![enter()]);
            let mut next = input.next(&mut wait, None).unwrap();
            if next.is_none() {
                next = input.next(&mut wait, None).unwrap();
            }
            wait.takes_enter(next.unwrap().0)
        };
        assert!(!takes(1000, 1700, 1749, true), "too soon");
        assert!(takes(3000, 3700, 3750, true), "in time");
        assert!(!takes(5000, 5010, 6000, false), "found after a stop, so it may have come too soon");

        // two came at once, and the second starts a wait: the thread goes on until that is over
        word(7000, true, vec![key('a'), enter()]);
        let mut wait = Wait::<u8>::default();
        for _ in 0..2 {
            assert!(input.next(&mut wait, None).unwrap().is_some());
            assert_ne!(input.rest.load(Ordering::SeqCst), input.took, "it rests with a key not handled yet");
        }
        wait.start(7000);
        word(7750, true, vec![]);
        assert_eq!((input.next(&mut wait, None).unwrap(), wait.over()), (None, true));
        word(9000, true, vec![enter()]);
        input.next(&mut wait, None).unwrap();
        assert_eq!(input.rest.load(Ordering::SeqCst), input.took - 1, "it rested until this key");
    }
}
