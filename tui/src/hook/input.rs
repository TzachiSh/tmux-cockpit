//! The hook's payload, read under two bounds so no writer holds the hook (#320, #322, #746). At
//! most `max` bytes, and what arrived within [`WAIT`]: a writer that sends neither the
//! payload's end nor EOF is cut there, and the verb reads what came. A Stop's has no byte bound and
//! [`STOP_WAIT`] ([`bounds`]). A read error ends the payload
//! as EOF does. Where the payload ends is its verb's [`End`]. A sub verb's and `session`'s end at
//! the close of the one JSON value, on one line or pretty-printed over several (#2340, #2112).
//! acct-note's ends at its first newline ([`first_line`]), as the shell's
//! `bound 2 head -n 1 | head -c 262144` read it.
//! Nothing past `max` is taken from the pipe: it stays for its writer, as bash's capped read left
//! it (#1137). So the read takes stdin through a file of its own ([`stdin`]).
use super::Verb;
use std::io::{ErrorKind, Read};
use std::os::fd::AsFd;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long the payload may take to arrive.
pub const WAIT: Duration = Duration::from_secs(2);
/// How long a Stop's payload may take (#743): its final message comes before the in-flight array,
/// and a 1 MB one through a 64 KiB pipe on a loaded box, or a writer that pauses, took past 2 s,
/// which showed done with subagents in flight. A writer that never ends holds the Stop this long.
pub const STOP_WAIT: Duration = Duration::from_secs(10);
/// The longest payload read, but for a Stop's: what came after is never seen.
pub const MAX: usize = 256 * 1024;
/// The most one read takes from the pipe.
const CHUNK: usize = 8192;
/// The most bytes the reader parses for one payload, its parses together: 3 times [`MAX`]. With
/// the final parse in [`read`] and the one in [`cut`], each of at most [`MAX`], a payload costs at
/// most 1310720 bytes parsed, 5 times [`MAX`], whatever the size of each read (#2340).
const BUDGET: usize = 3 * MAX;

/// The bounds of a payload's read, the wait, the most bytes and where it ends, chosen by the hook
/// verb that reads it, none for acct-note, whose payload ends at its first newline. A Stop's,
/// `sub-reconcile`'s, has no byte bound and [`STOP_WAIT`], as agent-state's done read the Stop's
/// whole line within 10 s (#310, #743): `background_tasks` comes after `last_assistant_message`,
/// which can be any size, and a byte bound would cut the in-flight array off a long final message
/// and show a busy agent as done. Every other verb's is [`MAX`] and [`WAIT`].
pub fn bounds(verb: Option<Verb>) -> (Duration, usize, End) {
    match verb {
        Some(Verb::SubReconcile) => (STOP_WAIT, usize::MAX, End::Value),
        Some(_) => (WAIT, MAX, End::Value),
        None => (WAIT, MAX, End::Line(first_line)),
    }
}

/// A verb's test of the bytes read so far, at each newline: true ends the read there.
pub type Done = fn(&[u8]) -> bool;

/// Where a verb's payload ends.
#[derive(Debug, Clone, Copy)]
pub enum End {
    /// At the close of the one JSON value it starts with ([`close_of`], #2340).
    Value,
    /// At a newline where the verb's test passes on the bytes before it.
    Line(Done),
}

/// Ends the payload at its first newline.
pub fn first_line(_: &[u8]) -> bool {
    true
}

/// What [`close_of`] found in the bytes so far.
#[derive(Debug, PartialEq, Eq)]
enum Close {
    /// The value closes after this many bytes.
    At(usize),
    /// The bytes so far are the start of a value, or none: more may close it.
    More,
    /// The bytes are no JSON value, and no more bytes can make them one.
    Not,
}

/// The first JSON value in `b`, by serde_json's StreamDeserializer, which reads a value that comes
/// in parts: an EOF error asks for more bytes, and `byte_offset` is where a whole value ends
/// (<https://docs.rs/serde_json/1.0.151/serde_json/struct.StreamDeserializer.html>).
fn close_of(b: &[u8]) -> Close {
    let mut s = serde_json::Deserializer::from_slice(b).into_iter::<serde::de::IgnoredAny>();
    match s.next() {
        Some(Ok(_)) => Close::At(s.byte_offset()),
        Some(Err(e)) if !e.is_eof() => Close::Not,
        _ => Close::More,
    }
}

/// Stdin as a file of its own, which takes from the pipe only what each read asks for:
/// `std::io::stdin()` reads ahead into a buffer of 8 KiB. A failed dup (no fd 0) reads as no
/// payload, as `std::io::stdin()` reads a closed fd 0.
pub fn stdin() -> Box<dyn Read + Send> {
    match std::io::stdin().as_fd().try_clone_to_owned() {
        Ok(fd) => Box::new(std::fs::File::from(fd)),
        Err(_) => Box::new(std::io::empty()),
    }
}

/// The bytes of `r` up to where `end` says the payload ends, at most `max`, as much of them as
/// arrived within `wait`. A thread reads, so a read that never returns holds only that thread,
/// which ends with the process.
///
/// [`End::Line`]: before the first newline where its test passes. A newline where it fails stays
/// in.
///
/// [`End::Value`]: up to the close of the one JSON value, and bytes after it are dropped. The
/// thread parses what it holds once a close brace has arrived since its last parse, after a short
/// read, one that gave fewer bytes than it asked for: the source had no more ready
/// (<https://doc.rust-lang.org/std/io/trait.Read.html#tymethod.read>, read(2)). Its parses
/// together stay within [`BUDGET`], so a writer of one byte at a time costs no more than one of
/// a whole payload at once. On a close it stops reading, and so does text that is no JSON value. A
/// read that is full when the pipe has no more bytes, or a budget spent, leaves the close to the
/// end of the read, at EOF, `max` or `wait`. One parse here then drops the bytes after the value,
/// the one place that drops them: `close_of` of a prefix that holds the whole value gives the
/// same offset as of all the bytes.
pub fn read<R: Read + Send + 'static>(mut r: R, wait: Duration, max: usize, end: End) -> Vec<u8> {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; CHUNK];
        let mut seen = Vec::new();
        let (mut brace, mut parsed) = (false, 0);
        while seen.len() < max {
            let ask = (max - seen.len()).min(CHUNK);
            let n = match r.read(&mut buf[..ask]) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let from = seen.len();
            let mut stop = false;
            match end {
                End::Line(done) => {
                    for &b in &buf[..n] {
                        if b == b'\n' && done(&seen) {
                            stop = true;
                            break;
                        }
                        seen.push(b);
                    }
                }
                End::Value => {
                    seen.extend_from_slice(&buf[..n]);
                    brace |= buf[..n].contains(&b'}');
                    if brace && n < ask && parsed + seen.len() <= BUDGET {
                        parsed += seen.len();
                        brace = false;
                        stop = close_of(&seen) != Close::More;
                    }
                }
            }
            if tx.send(seen[from..].to_vec()).is_err() || stop {
                break;
            }
        }
    });
    let by = Instant::now() + wait;
    let mut line = Vec::new();
    while let Some(left) = by.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(part) => line.extend(part),
            Err(_) => break,
        }
    }
    if matches!(end, End::Value)
        && let Close::At(len) = close_of(&line)
    {
        line.truncate(len);
    }
    line
}

/// Whether a payload [`read`] gave stopped at its bound `max`, the one rule for the trace and the
/// verbs. The read never takes more, so one of `max` bytes may have had more behind it, unless it
/// is one whole JSON value, as [`End::Value`] reads it: then its close is in, and nothing of it is
/// cut (#2340). So in that mode a payload is cut only when its value is still open at `max`.
pub fn cut(payload: &[u8], max: usize) -> bool {
    payload.len() >= max && close_of(payload) != Close::At(payload.len())
}
