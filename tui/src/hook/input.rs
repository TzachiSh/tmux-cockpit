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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// #310, #743: a Stop's read has no byte bound and waits 10 s, so a final message past 256 KB
    /// still leaves the in-flight array after it. Every other verb's is 256 KB and 2 s.
    #[test]
    fn a_stops_read_has_no_byte_bound_and_the_others_256_kb() {
        let (wait, max, _) = bounds(Some(Verb::SubReconcile));
        assert_eq!((wait, max), (STOP_WAIT, usize::MAX));
        for v in [Some(Verb::SubStart), Some(Verb::Session), Some(Verb::Error), None] {
            let (w, m, _) = bounds(v);
            assert_eq!((w, m), (WAIT, MAX), "{v:?}");
        }
        let big = format!(
            r#"{{"last_assistant_message":"{}","background_tasks":[{{"type":"subagent"}}]}}"#,
            "x".repeat(4 * MAX)
        );
        let got = read(Cursor::new(big.clone().into_bytes()), wait, max, End::Value);
        assert_eq!(got, big.as_bytes());
        assert!(!cut(&got, max));
    }

    /// Sends its bytes, then blocks for good, as a writer that never closes the pipe.
    struct Held(Option<Vec<u8>>);

    impl Read for Held {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.take() {
                Some(b) => {
                    buf[..b.len()].copy_from_slice(&b);
                    Ok(b.len())
                }
                None => loop {
                    std::thread::park();
                },
            }
        }
    }

    #[test]
    fn the_first_line_alone_without_its_newline() {
        let r = Cursor::new(b"{\"a\":1}\n{\"b\":2}\n".to_vec());
        assert_eq!(read(r, WAIT, MAX, End::Line(first_line)), b"{\"a\":1}");
    }

    #[test]
    fn a_line_past_the_bound_is_cut_there() {
        let r = Cursor::new(vec![b'x'; 3 * MAX]);
        assert_eq!(read(r, WAIT, MAX, End::Line(first_line)).len(), MAX);
        assert_eq!(read(Cursor::new(b"abcdef\n".to_vec()), WAIT, 4, End::Line(first_line)), b"abcd");
    }

    #[test]
    fn a_payload_read_to_its_bound_is_cut() {
        assert!(cut(&read(Cursor::new(b"abcdef\n".to_vec()), WAIT, 4, End::Line(first_line)), 4));
        assert!(!cut(&read(Cursor::new(b"abc\n".to_vec()), WAIT, 4, End::Line(first_line)), 4));
    }

    #[test]
    fn a_writer_that_never_ends_the_line_is_cut_at_the_wait() {
        let at = Instant::now();
        let got = read(
            Held(Some(b"{\"session_id\":\"s\"".to_vec())),
            Duration::from_millis(200),
            MAX,
            End::Line(first_line),
        );
        assert_eq!(got, b"{\"session_id\":\"s\"");
        assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    }

    /// Counts the bytes taken from it.
    struct Counted(Cursor<Vec<u8>>, std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
            Ok(n)
        }
    }

    #[test]
    fn nothing_past_the_bound_is_taken_from_the_pipe() {
        let taken = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let got = read(
            Counted(Cursor::new(vec![b'x'; 20_000]), taken.clone()),
            WAIT,
            4096,
            End::Line(first_line),
        );
        assert_eq!((got.len(), taken.load(std::sync::atomic::Ordering::SeqCst)), (4096, 4096));
    }

    #[test]
    fn no_payload_is_an_empty_one() {
        assert_eq!(read(Cursor::new(Vec::new()), WAIT, MAX, End::Line(first_line)), b"");
    }

    /// Gives its parts one read each, then EOF, and counts the bytes taken from it.
    struct Parts(std::collections::VecDeque<Vec<u8>>, std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl Read for Parts {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(mut p) = self.0.pop_front() else { return Ok(0) };
            let n = p.len().min(buf.len());
            buf[..n].copy_from_slice(&p[..n]);
            if n < p.len() {
                self.0.push_front(p.split_off(n));
            }
            self.1.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
            Ok(n)
        }
    }

    /// [`read`] of `parts` with [`End::Value`], and the bytes it took from them.
    fn value_of(parts: &[&[u8]]) -> (Vec<u8>, usize) {
        let taken = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = Parts(parts.iter().map(|p| p.to_vec()).collect(), taken.clone());
        let got = read(r, WAIT, MAX, End::Value);
        (got, taken.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// `v` and then `tail`, one byte per read.
    fn bytes_of(v: &str, tail: &str) -> Vec<Vec<u8>> {
        v.bytes().chain(tail.bytes()).map(|b| vec![b]).collect()
    }

    /// #2340: a payload on one line reads as its value, without the newline or what follows.
    #[test]
    fn a_value_on_one_line_reads_without_its_newline() {
        assert_eq!(value_of(&[b"{\"a\":1}\n{\"b\":2}\n"]).0, b"{\"a\":1}");
    }

    /// #2340: a pretty-printed payload, one member per line, reads whole: the read ends at its
    /// close, not at its first newline.
    #[test]
    fn a_pretty_printed_value_reads_whole() {
        let v = "{\n  \"session_id\": \"s1\",\n  \"tool_input\": {\n    \"task_id\": \"t1\"\n  }\n}";
        assert_eq!(value_of(&[format!("{v}\n").as_bytes()]).0, v.as_bytes());
    }

    /// #2340: bytes after the value, a second value or text, are not in the payload, and nothing
    /// after the read that holds the close is taken from the pipe.
    #[test]
    fn bytes_after_the_value_are_dropped_and_no_later_read_is_taken() {
        for first in [&b"{\"a\":1} {\"b\":2}"[..], b"{\"a\":1}xyz"] {
            assert_eq!(value_of(&[first, b"more"]), (b"{\"a\":1}".to_vec(), first.len()));
        }
    }

    /// #2340: a close that arrives in a later read than the value's start reads whole.
    #[test]
    fn a_value_split_across_reads_reads_whole() {
        assert_eq!(value_of(&[b"{\"a\":", b"1}", b"tail"]), (b"{\"a\":1}".to_vec(), 7));
    }

    /// #2340: text that is no JSON value ends the read at the read that shows it.
    #[test]
    fn text_that_is_no_value_ends_the_read() {
        assert_eq!(value_of(&[b"x}", b"more"]), (b"x}".to_vec(), 2));
    }

    /// #2340: a pretty-printed value written one byte at a time parses, and the read stops at
    /// its close: no byte after it is taken.
    #[test]
    fn a_pretty_printed_value_in_one_byte_reads_parses_and_stops_at_its_close() {
        let v = format!(
            "{{\n  \"session_id\": \"s1\",\n  \"m\": \"{}\",\n  \"o\": {{\"k\": 1}}\n}}",
            "x".repeat(250)
        );
        let parts = bytes_of(&v, "\ntext after");
        let (got, taken) = value_of(&parts.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert!(serde_json::from_slice::<serde_json::Value>(&got).is_ok());
        assert_eq!((got, taken), (v.as_bytes().to_vec(), v.len()));
    }

    /// #2340: the reader's parses stay within [`BUDGET`]. One byte at a time, with a close brace
    /// every 4 bytes, the parses pass it before the value closes: the reader then parses no more
    /// and reads to EOF, and the parse at the end drops the bytes after the value.
    #[test]
    fn one_byte_reads_spend_the_parse_budget_then_read_to_the_end() {
        let v = format!("{{\n\"a\": [\n{}{{}}\n]\n}}", "{},\n".repeat(1500));
        let tail = "\ntext after";
        let parts = bytes_of(&v, tail);
        let (got, taken) = value_of(&parts.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert_eq!((got, taken), (v.as_bytes().to_vec(), v.len() + tail.len()));
    }

    /// #2340: a whole value of exactly `max` bytes, with more bytes behind it, reads whole and is
    /// no cut: its close is in.
    #[test]
    fn a_whole_value_of_exactly_max_bytes_is_no_cut() {
        let mut v = b"{\"m\":\"".to_vec();
        v.resize(62, b'x');
        v.extend_from_slice(b"\"}");
        let got = read(Cursor::new([v.as_slice(), b"tail"].concat()), WAIT, 64, End::Value);
        assert_eq!((got.len(), cut(&got, 64)), (64, false));
    }

    /// #2340: an unclosed value longer than `max` is cut at `max`, and nothing past it is taken.
    #[test]
    fn an_unclosed_value_is_cut_at_the_bound() {
        let taken = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut p = b"{\"m\":\"".to_vec();
        p.resize(20_000, b'x');
        let got = read(Counted(Cursor::new(p), taken.clone()), WAIT, 4096, End::Value);
        assert_eq!((got.len(), taken.load(std::sync::atomic::Ordering::SeqCst)), (4096, 4096));
        assert!(cut(&got, 4096));
    }
}
