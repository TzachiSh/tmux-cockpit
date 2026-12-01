//! The hook's payload: stdin's first line, read under two bounds so no writer holds the hook
//! (#320, #322, #746). At most [`MAX`] bytes, and what arrived within [`WAIT`]: a writer that
//! sends neither a newline nor EOF is cut there, and the verb reads what came. A read error
//! ends the line as EOF does. The shell read it with `bound 2 head -n 1 | head -c 262144`.
use std::io::{ErrorKind, Read};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long the payload may take to arrive.
pub const WAIT: Duration = Duration::from_secs(2);
/// The longest payload read: what came after is never seen.
pub const MAX: usize = 256 * 1024;

/// The first line of `r` without its newline, at most `max` bytes, as much of it as arrived
/// within `wait`. A thread reads, so a read that never returns holds only that thread, which
/// ends with the process.
pub fn read<R: Read + Send + 'static>(mut r: R, wait: Duration, max: usize) -> Vec<u8> {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut got = 0;
        while got < max {
            let n = match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let end = buf[..n].iter().position(|&b| b == b'\n');
            let part = &buf[..end.unwrap_or(n).min(max - got)];
            got += part.len();
            if tx.send(part.to_vec()).is_err() || end.is_some() {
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
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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
        assert_eq!(read(r, WAIT, MAX), b"{\"a\":1}");
    }

    #[test]
    fn a_line_past_the_bound_is_cut_there() {
        let r = Cursor::new(vec![b'x'; 3 * MAX]);
        assert_eq!(read(r, WAIT, MAX).len(), MAX);
        assert_eq!(read(Cursor::new(b"abcdef\n".to_vec()), WAIT, 4), b"abcd");
    }

    #[test]
    fn a_writer_that_never_ends_the_line_is_cut_at_the_wait() {
        let at = Instant::now();
        let got = read(Held(Some(b"{\"session_id\":\"s\"".to_vec())), Duration::from_millis(200), MAX);
        assert_eq!(got, b"{\"session_id\":\"s\"");
        assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    }

    #[test]
    fn no_payload_is_an_empty_one() {
        assert_eq!(read(Cursor::new(Vec::new()), WAIT, MAX), b"");
    }
}
