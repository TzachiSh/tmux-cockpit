//! `claude setup-token | cockpit-tui accounts token <account>` (#1817): the setup-token of one
//! account, taken out of what `claude setup-token` prints and kept in that account's token file,
//! [`token_path`]. Every line of the output is shown on stdout as it comes, but the lines that hold
//! a token, so the token is never on the screen. A line that waits for input, such as a prompt, is
//! shown at once up to where a token could start.
//!
//! A program that writes into a pipe may cut a long line at 80 columns. A token that reaches the
//! 80-column edge, with nothing after it but a box border, may go on in the next line: a next line
//! of token characters alone (a border and blanks aside) is joined to it and not shown, and any
//! other next line refuses the capture, as the token may be cut, and is not shown either. A line
//! that ends at the edge with the first characters of a token is held the same way. A token, or
//! the start of one, that ends a line short of the edge may have been cut at another width: when
//! the next line's first word, a border and blanks aside, goes on with it in token characters, the
//! capture is refused and that line is not shown, nor the next ones while they go on. A line that
//! ends in the start of a token waits for the next line before it is shown. A line whose bytes and
//! drawn text hold a token start a different number of times, as when one is in an escape's payload
//! or an escape splits one, is not shown either. So no line that holds a part of a token is
//! shown. [`Capture`] holds these rules, with no file, terminal or process.
//!
//! The token goes to its file and nowhere else: never argv, the environment, a log or a tmux
//! option. The folder is a private folder ([`own_leaf`](crate::store::own_leaf)), and the file is
//! written 0600 through a temp file renamed into place
//! ([`replace_file`](crate::store::replace_file)). No token, two different tokens or a cut one
//! writes nothing and says why. The owner answered that the cockpit may keep one setup-token per
//! pool account in a 0600 file on 2026-12-08:
//! <https://github.com/TzachiSh/tmux-cockpit/issues/1599#issuecomment-7511011223>.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The column a program writing into a pipe cuts a long line at.
const WIDTH: usize = 80;
/// What every setup-token starts with, before its digit and its `-`.
const START: &[u8] = b"sk-ant-oat0";
/// [`START`], its digit and its dash, `#` for the digit: the start of a token a line may end in.
const TEMPLATE: &str = "sk-ant-oat0#-";
/// The box borders a printer may draw around the token.
const BORDERS: [char; 4] = ['│', '┃', '║', '|'];
/// Why a token that reaches the edge is refused when the next line does not go on with it.
const CUT: &str = "the token reaches the 80-column edge and the next line does not go on with it, so it may be cut";
/// Why a token that ends a line short of the edge is refused when the next line goes on with it.
const GOES_ON: &str = "a token ends a line and the next line goes on with token characters, so it may be cut";

/// The setup-token captured from a printer's output, as [`Capture::feed`] gets it piece by piece.
#[derive(Default)]
pub struct Capture {
    tokens: Vec<String>,
    /// A token, or the start of one, that reached the edge: the next line may go on with it.
    wrap: Option<String>,
    /// A token, or the start of one, that ended a line short of the edge.
    held: Option<Held>,
    problem: Option<&'static str>,
    /// The bytes of the line not ended yet, and how many of them are shown.
    buf: Vec<u8>,
    shown: usize,
}

impl Capture {
    pub fn new() -> Capture {
        Capture::default()
    }

    /// The next bytes of the output: what to show for them now.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        self.buf.extend_from_slice(chunk);
        while let Some(nl) = self.buf.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.buf.drain(..=nl).collect();
            self.line(&raw[..nl], self.shown, &mut out);
            self.shown = 0;
        }
        let open = self.held.as_ref().is_some_and(|h| {
            let vis = visible(&self.buf);
            let (word, after) = first_word(&vis);
            !after.is_empty() && !goes_on(&h.text, word)
        });
        if open && let Some(h) = self.held.take() {
            out.extend(h.show);
        }
        if self.wrap.is_none() && self.held.is_none() && !masked(&self.buf) {
            let cut = safe(&self.buf);
            if cut > self.shown {
                out.extend_from_slice(&self.buf[self.shown..cut]);
                self.shown = cut;
            }
        }
        out
    }

    /// The end of the output: what is left to show, then the one token, or why there is none to
    /// keep.
    pub fn end(mut self) -> (Vec<u8>, Result<String, String>) {
        let mut out = vec![];
        if !self.buf.is_empty() {
            let raw = std::mem::take(&mut self.buf);
            self.line(&raw, self.shown, &mut out);
        }
        if let Some(h) = self.held.take() {
            out.extend(h.show);
        }
        if self.wrap.is_some() {
            self.problem = self.problem.or(Some(CUT));
        }
        let mut distinct = self.tokens;
        distinct.sort();
        distinct.dedup();
        let got = match (self.problem, distinct.len()) {
            (Some(why), _) => Err(why.to_string()),
            (None, 0) => Err("no setup-token in the output".to_string()),
            (None, n) if n > 1 => Err(format!("{n} different tokens in the output")),
            (None, _) => Ok(distinct.remove(0)),
        };
        (out, got)
    }

    /// One whole line, `shown` of its bytes already shown.
    fn line(&mut self, raw: &[u8], shown: usize, out: &mut Vec<u8>) {
        let vis = visible(raw);
        let mut hide = false;
        if let Some(held) = self.held.take() {
            let (word, after) = first_word(&vis);
            if goes_on(&held.text, word) {
                self.problem = self.problem.or(Some(GOES_ON));
                hide = true;
                if held.cut {
                    out.push(b'\n');
                }
                if ends(after) {
                    self.held = Some(Held::quiet(held.text + &word.iter().collect::<String>()));
                    return;
                }
            } else {
                out.extend(held.show);
            }
        }
        if let Some(mut joined) = self.wrap.take() {
            let piece = trim(trim(&vis, char::is_whitespace), |c| BORDERS.contains(&c));
            let piece = trim(piece, char::is_whitespace);
            if !piece.is_empty() && piece.iter().all(|&c| is_piece(c)) {
                joined.extend(piece.iter());
                let end = rfind(&vis, piece).map_or(0, |i| i + piece.len());
                if edge(&vis, end) {
                    self.wrap = Some(joined);
                } else {
                    self.finish(&joined);
                    self.held = Some(Held::quiet(joined));
                }
                return;
            }
            self.problem = self.problem.or(Some(CUT));
            hide = true;
        }
        let found = tokens(&vis);
        let Some(&(last_start, last_end)) = found.last() else {
            let tail = trim_end(
                trim_end(trim_end(&vis, char::is_whitespace), |c| BORDERS.contains(&c)),
                char::is_whitespace,
            );
            let part = started(tail);
            if !part.is_empty() && full(&vis) {
                self.wrap = Some(part);
                if shown > 0 {
                    out.push(b'\n');
                }
                return;
            }
            let show = if hide || masked(raw) {
                if shown > 0 { b"\n".to_vec() } else { vec![] }
            } else {
                [&raw[shown.min(raw.len())..], &b"\n"[..]].concat()
            };
            if part.is_empty() {
                out.extend(show);
            } else {
                self.held = Some(Held {
                    text: part,
                    show,
                    cut: shown > 0,
                });
            }
            return;
        };
        if shown > 0 {
            out.push(b'\n');
        }
        for &(s, e) in &found[..found.len() - 1] {
            self.tokens.push(vis[s..e].iter().collect());
        }
        let last: String = vis[last_start..last_end].iter().collect();
        if edge(&vis, last_end) {
            self.wrap = Some(last);
        } else {
            self.tokens.push(last.clone());
            if ends(&vis[last_end..]) {
                self.held = Some(Held::quiet(last));
            }
        }
    }

    /// A token put together from the lines it was cut over.
    fn finish(&mut self, joined: &str) {
        let chars: Vec<char> = joined.chars().collect();
        if tokens(&chars) == [(0, chars.len())] {
            self.tokens.push(joined.to_string());
        } else {
            self.problem = self.problem.or(Some("a token cut at the 80-column edge could not be put together"));
        }
    }
}

/// A token, or the start of one, that ended a line short of the edge, as [`Capture`] holds it until
/// the next line says whether it goes on.
struct Held {
    text: String,
    /// What to show of the line it ended when the next line does not go on with it.
    show: Vec<u8>,
    /// Part of that line is shown already, so a newline ends it when the rest is not shown.
    cut: bool,
}

impl Held {
    /// `text`, from a line that has nothing left to show.
    fn quiet(text: String) -> Held {
        Held {
            text,
            show: vec![],
            cut: false,
        }
    }
}

/// What a line shows on a terminal: its bytes as text, the escapes out by
/// [`strip_escapes`](crate::panel::action::strip_escapes).
fn visible(raw: &[u8]) -> Vec<char> {
    crate::panel::action::strip_escapes(&String::from_utf8_lossy(raw)).chars().collect()
}

/// The first word of `vis`, after a blank, a box border and a blank, as far as it is made of token
/// characters, and the rest of the line after it.
fn first_word(vis: &[char]) -> (&[char], &[char]) {
    let start = |s: &[char]| s.iter().position(|c| !c.is_whitespace()).unwrap_or(s.len());
    let mut rest = &vis[start(vis)..];
    if rest.first().is_some_and(|c| BORDERS.contains(c)) {
        rest = &rest[1..];
    }
    let rest = &rest[start(rest)..];
    rest.split_at(rest.iter().take_while(|&&c| is_piece(c)).count())
}

/// Whether a line whose first word is `word` goes on with `held`, the token or the start of one
/// that the line before ended in: the two make a token, or the start of one.
fn goes_on(held: &str, word: &[char]) -> bool {
    let joined: Vec<char> = held.chars().chain(word.iter().copied()).collect();
    !word.is_empty() && (tokens(&joined).first().is_some_and(|&(s, _)| s == 0) || started(&joined).chars().count() == joined.len())
}

/// Nothing but blanks and one box border in `after`, the rest of a line.
fn ends(after: &[char]) -> bool {
    let after = trim(after, char::is_whitespace);
    after.is_empty() || (after.len() == 1 && BORDERS.contains(&after[0]))
}

/// A character a token is made of after its start: ASCII letters, digits, `_` and `-`.
fn is_piece(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Each token in `vis`, `sk-ant-oat0`, a digit, `-`, then one or more of [`is_piece`], by its
/// start and end, left to right, none overlapping.
fn tokens(vis: &[char]) -> Vec<(usize, usize)> {
    let head: Vec<char> = START.iter().map(|&b| char::from(b)).collect();
    let mut found = vec![];
    let mut i = 0;
    while i < vis.len() {
        let starts = vis[i..].starts_with(&head)
            && vis.get(i + head.len()).is_some_and(char::is_ascii_digit)
            && vis.get(i + head.len() + 1) == Some(&'-');
        let body = i + head.len() + 2;
        let end = body + vis[body.min(vis.len())..].iter().take_while(|&&c| is_piece(c)).count();
        if starts && end > body {
            found.push((i, end));
            i = end;
        } else {
            i += 1;
        }
    }
    found
}

/// The line fills the 80 columns exactly, as each line but the last of a cut one does.
fn full(vis: &[char]) -> bool {
    trim_end(vis, char::is_whitespace).len() == WIDTH
}

/// A token piece that ends at `end` may run on: the line is full, and only a blank and a box
/// border follow the piece.
fn edge(vis: &[char], end: usize) -> bool {
    let after = trim_end(&vis[end.min(vis.len())..], char::is_whitespace);
    let after = after.strip_prefix(&[' ']).unwrap_or(after);
    full(vis) && (after.is_empty() || (after.len() == 1 && BORDERS.contains(&after[0])))
}

/// The longest end of `tail` that is the start of a token and begins a word, or empty.
fn started(tail: &[char]) -> String {
    let template: Vec<char> = TEMPLATE.chars().collect();
    for k in (1..=tail.len().min(template.len())).rev() {
        let s = &tail[tail.len() - k..];
        let before = if tail.len() > k { tail[tail.len() - k - 1] } else { ' ' };
        if is_piece(before) {
            continue;
        }
        if template.iter().zip(s).all(|(&t, &c)| t == c || (t == '#' && c.is_ascii_digit())) {
            return s.iter().collect();
        }
    }
    String::new()
}

/// Whether the bytes of a line and the text they draw hold [`START`] a different number of times.
/// A token start in an escape's payload is in the bytes and not in the text, and one that an escape
/// splits is in the text and not in the bytes. Either way one reading misses it, so those bytes are
/// not shown.
fn masked(raw: &[u8]) -> bool {
    let count = |b: &[u8]| b.windows(START.len()).filter(|w| *w == START).count();
    let vis: String = visible(raw).into_iter().collect();
    count(raw) != count(vis.as_bytes())
}

/// How much of a line not ended yet can be shown now: up to where a token could start.
fn safe(buf: &[u8]) -> usize {
    (0..buf.len())
        .find(|&i| buf[i] == b's' && (buf[i..].starts_with(START) || START.starts_with(&buf[i..])))
        .unwrap_or(buf.len())
}

/// `s` without the leading and trailing characters `drop` names.
fn trim(s: &[char], drop: impl Fn(char) -> bool + Copy) -> &[char] {
    let start = s.iter().position(|&c| !drop(c)).unwrap_or(s.len());
    trim_end(&s[start..], drop)
}

/// `s` without the trailing characters `drop` names.
fn trim_end(s: &[char], drop: impl Fn(char) -> bool) -> &[char] {
    let end = s.iter().rposition(|&c| !drop(c)).map_or(0, |i| i + 1);
    &s[..end]
}

/// Where `piece` starts in `vis` for the last time.
fn rfind(vis: &[char], piece: &[char]) -> Option<usize> {
    (0..=vis.len().checked_sub(piece.len())?)
        .rev()
        .find(|&i| vis[i..].starts_with(piece))
}

/// Account `account`'s token file: `tmux-cockpit/tokens/<account>` in the config folder of
/// [`xdg_dir`](crate::store::xdg_dir), `XDG_CONFIG_HOME` else `~/.config`. `None` with neither.
pub fn token_path(config_home: Option<&str>, home: Option<&str>, account: &str) -> Option<PathBuf> {
    Some(
        crate::store::xdg_dir(config_home, home, ".config")?
            .join("tmux-cockpit/tokens")
            .join(account),
    )
}

/// `token` as the whole of `path`, a line, in its private folder: made when missing, refused when
/// it is no private folder of this user, and the file written 0600 through `<account>~tmp` beside it.
pub fn place(path: &Path, token: &str) -> Result<(), String> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(format!("{} is no file path", crate::store::shown(path)));
    };
    crate::store::own_leaf(dir, crate::store::euid())?;
    let tmp = dir.join(format!("{}~tmp", name.to_string_lossy()));
    crate::store::replace_file(dir, &tmp, path, format!("{token}\n").as_bytes())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}

/// `cockpit-tui accounts token <account>`: stdin through [`Capture`], its lines shown on stdout,
/// then the token kept by [`place`] in [`token_path`], and where it went on stdout. Err, with
/// nothing written, for no config folder and for a name that is no account, both before stdin is
/// read, for a stdin that cannot be read, for a stdout that takes no write, and for each refusal of
/// [`Capture::end`] and [`place`].
pub(crate) fn capture(account: &str) -> Result<(), String> {
    let var = |k| std::env::var(k).ok();
    let path = token_path(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref(), account)
        .ok_or("no config folder: neither XDG_CONFIG_HOME nor HOME is an absolute path")?;
    let listed = crate::data::accounts::read()?.accounts;
    super::account_run(&listed, account)?;
    let mut stdout = std::io::stdout().lock();
    let mut show = |b: &[u8]| {
        stdout
            .write_all(b)
            .and_then(|()| stdout.flush())
            .map_err(|e| format!("cannot show the output: {e}, nothing was written"))
    };
    let mut cap = Capture::new();
    let mut stdin = std::io::stdin().lock();
    let mut chunk = [0u8; 65536];
    loop {
        let n = match stdin.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("cannot read the output: {e}, nothing was written")),
        };
        show(&cap.feed(&chunk[..n]))?;
    }
    let (rest, got) = cap.end();
    show(&rest)?;
    let token = got.map_err(|why| format!("nothing was written: {why}"))?;
    place(&path, &token).map_err(|why| format!("nothing was written: {why}"))?;
    show(format!("cockpit-tui: accounts: {account}'s token is in {}\n", crate::store::shown(&path)).as_bytes())
}
