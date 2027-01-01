//! Secrets blanked before a screen leaves the box. Hand-matched so the crate
//! takes no regex dependency; each matcher mirrors one of type-panel's patterns.
use super::action::sanitize;
use super::{boundary_at, boundary_before, ci, skip_ws};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

pub const HIDDEN: &str = "[hidden]";

/// A match at `i`: the text in `i..keep` survives, `keep..end` becomes [`HIDDEN`].
type Matcher = fn(&str, usize) -> Option<(usize, usize)>;

/// One pass per pattern, in order, like successive `re.subn` calls: a later
/// pattern sees the earlier markers, which is why `sk-ant-` goes before `sk-`.
/// Each has its secret's kind in words, for a warning that must not show the secret.
static PASSES: [(&str, Matcher); 11] = [
    ("a private key", pem),
    ("an Anthropic key", sk_ant),
    ("an API key", sk),
    ("a GitHub token", github),
    ("an AWS key id", akia),
    ("a JWT", jwt),
    ("a Slack token", slack),
    ("a Coder token", coder),
    ("a value named as a password or token", key_value),
    // last, on what the others left: it takes one word, which may be the name of the pair behind it
    ("a value named as a password or token", flag),
    // on a text of its own, see [`searches`]
    PLACED,
];
const PLACED: (&str, Matcher) = ("a password in a command or an address", placed);

/// The text with every secret replaced, and how many were.
pub fn redact(text: &str) -> (String, usize) {
    let found = searches(text, Search::all);
    hide(text, found, str::to_string)
}

/// The kind of each secret [`redact`] would hide in `text`, in words.
pub fn kinds(text: &str) -> Vec<&'static str> {
    let mut t = Search::new(text, &PASSES);
    let mut kinds = vec![];
    for (kind, m) in PASSES {
        let was = t.text.clone();
        t.pass(m);
        // a marker behind `password:` matches too, and there is nothing left to hide
        if t.text != was && !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds
}

/// [`redact`] for text from outside the code (#936): the raw text, then the text
/// cleaned (`action::sanitize`), then that again. Neither pass alone is enough.
/// A direction control inside a key cuts it into runs too short to match, and
/// only the cleaned text joins them; one between a word and a key is the
/// boundary the matchers need, and only the raw text has it. A key split after
/// its first run already matched has its head hidden by the first pass, and
/// [`Search::clean`] hides the tail the cleaning would join to the marker. A key
/// both glued and split by such controls is missed by both passes.
pub fn redact_clean(text: &str) -> (String, usize) {
    hide(text, cleaned(text), sanitize)
}

/// [`redact_clean`] for text that may come from a terminal (#3301). A program that wraps its own text breaks a long
/// key into rows, with an indent before each, and no matcher reads on over that. So each key is looked for over the
/// breaks too. It is hidden on each of its rows, and is one secret in the count.
pub fn redact_rows(text: &str) -> (String, usize) {
    let mut found = cleaned(text);
    let mut from = 0;
    let rows: Vec<_> = (text.split('\n'))
        .map(|row| {
            let at = from..from + row.len();
            from = at.end + 1;
            at
        })
        .collect();
    for i in 0..rows.len() {
        // a value under its name, `Bearer` or `token:`, may be broken itself
        for under in [false, true] {
            found.extend(broken(text, &rows[i..], under));
        }
    }
    found.extend(wrapped(text, &rows));
    hide(text, found, sanitize)
}

fn cleaned(text: &str) -> Vec<Found> {
    searches(text, |t| {
        t.all();
        t.clean();
        t.all();
    })
}

/// What `look` finds with the passes, and with [`placed`] on a text of its own. So neither sees the other's markers, and
/// a password's place takes no name away from the passes.
fn searches(text: &str, look: fn(&mut Search)) -> Vec<Found> {
    let (named, placed) = PASSES.split_at(PASSES.len() - 1);
    let find = |passes| {
        let mut t = Search::new(text, passes);
        look(&mut t);
        t.found
    };
    let mut found = find(named);
    found.extend(find(placed));
    found
}

/// A part of the untouched text to hide.
struct Found {
    at: Range<usize>,
    /// It is the rest of a key that counts where it starts: on a row above, or before what the cleaning drops.
    rest: bool,
}

/// Every search says what to hide of the untouched text, and all of it is hidden here at once. So none of them can
/// take the name or the start by which another finds its key. `clean` is for the text between.
fn hide(text: &str, mut found: Vec<Found>, clean: fn(&str) -> String) -> (String, usize) {
    found.sort_by_key(|f| f.at.start);
    found.dedup_by(|b, a| {
        let same = b.at.start < a.at.end;
        if same {
            (a.at.end, a.rest) = (a.at.end.max(b.at.end), a.rest && b.rest);
        }
        same
    });
    let (mut out, mut from) = (String::with_capacity(text.len()), 0);
    for f in &found {
        out += &clean(&text[from..f.at.start]);
        out += HIDDEN;
        from = f.at.end;
    }
    (out + &clean(&text[from..]), found.iter().filter(|f| !f.rest).count())
}

/// The passes over a text. Each reads the markers of those before it, and what it finds is a place in the untouched text.
struct Search {
    passes: &'static [(&'static str, Matcher)],
    text: String,
    /// The place of each byte of `text`, and of its end, in the untouched one. A marker's is where its secret starts.
    from: Vec<usize>,
    found: Vec<Found>,
}

impl Search {
    fn new(text: &str, passes: &'static [(&'static str, Matcher)]) -> Self {
        Self {
            passes,
            text: text.into(),
            from: (0..=text.len()).collect(),
            found: vec![],
        }
    }

    fn all(&mut self) {
        self.passes.iter().for_each(|(_, m)| self.pass(*m));
    }

    fn pass(&mut self, m: Matcher) {
        let mut hits = vec![];
        let mut i = 0;
        while let Some(c) = self.text[i..].chars().next() {
            let hit = m(&self.text, i);
            i = hit.map_or(i + c.len_utf8(), |(_, end)| end);
            hits.extend(hit.map(|(keep, end)| (keep..end, HIDDEN)));
        }
        self.replace(hits);
    }

    /// Drops what the cleaning drops, and the tail of each split key: after a [`HIDDEN`] marker, characters the
    /// cleaning drops and the key characters behind them, as often as they alternate. Text right after a marker,
    /// with nothing the cleaning drops between, stays: it was there before the key was hidden.
    fn clean(&mut self) {
        // most characters are plain, and asking costs a string for each
        let plain = |c: char| (' '..='~').contains(&c);
        let dropped = |c: char| !plain(c) && sanitize(c.encode_utf8(&mut [0; 4])).is_empty();
        let mut hits = vec![];
        let mut i = 0;
        while let Some(c) = self.text[i..].chars().next() {
            let marker = self.text[i..].starts_with(HIDDEN);
            let start = i;
            i += if marker { HIDDEN.len() } else { 0 };
            let end = i;
            loop {
                let gone: usize = self.text[i..].chars().take_while(|&c| dropped(c)).map(char::len_utf8).sum();
                if gone == 0 {
                    break;
                }
                i += gone + if marker { run(&self.text, i + gone, tok) } else { 0 };
            }
            if i > end {
                hits.push(if marker { (start..i, HIDDEN) } else { (start..i, "") });
            } else if !marker {
                i += c.len_utf8();
            }
        }
        let known = self.found.len();
        self.replace(hits);
        self.found[known..].iter_mut().for_each(|f| f.rest = true);
    }

    /// Puts the text of each hit, the first one first, in its place. A marker's place is found.
    fn replace(&mut self, hits: Vec<(Range<usize>, &str)>) {
        if hits.is_empty() {
            return;
        }
        let (mut text, mut from) = (String::with_capacity(self.text.len()), Vec::with_capacity(self.from.len()));
        let mut done = 0;
        for (at, to) in hits {
            text += &self.text[done..at.start];
            from.extend_from_slice(&self.from[done..at.start]);
            let place = self.from[at.start]..self.from[at.end];
            text += to;
            from.resize(from.len() + to.len(), place.start);
            if !to.is_empty() {
                self.found.push(Found { at: place, rest: false });
            }
            done = at.end;
        }
        text += &self.text[done..];
        from.extend_from_slice(&self.from[done..]);
        (self.text, self.from) = (text, from);
    }
}

/// The most rows that one key is looked for in: 1,800 characters of it on the narrowest panel.
const ROWS: usize = 64;

/// The keys that start in the first of `rows` and go on in the next, each as its part of every row it is on.
///
/// A broken word fills its row, so the row under it reaches no further, and a row between two is that word alone
/// and ends where the first does. It asks for no width: a pane may have had another one when the rows were drawn.
/// The first word of the row under a whole key can be hidden with it, as nothing tells the two apart.
///
/// `under`: the first row ends in whole words, so its line break stays.
fn broken(text: &str, rows: &[Range<usize>], under: bool) -> Vec<Found> {
    // what can be on either side of a break in a key. A `/` starts the path of a list more often
    let ends = |b: u8| tok(b) || b".+=/".contains(&b);
    let starts = |b: u8| ends(b) && b != b'/';
    let blank = |c: char| c.is_whitespace();
    let (mut all, mut parts): (String, Vec<(usize, Range<usize>)>) = (String::new(), vec![]);
    let mut edge = 0;
    for pair in rows.windows(2).take(ROWS) {
        let (up, low) = inside(text, &pair[0], &pair[1]);
        let (a, b) = (&text[up.clone()], &text[low.clone()]);
        let (to, next) = (text[pair[0].start..up.end].width(), text[pair[1].start..low.end].width());
        if a.is_empty() || b.is_empty() {
            break;
        }
        if parts.is_empty() {
            all.push_str(a);
            edge = to;
            parts.push((0, up));
            if under {
                (all, edge) = (all + "\n" + b, next);
                parts.push((all.len() - b.len(), low));
                continue;
            }
        }
        let whole = parts.len() == 1 + usize::from(under) || !a.contains(blank);
        if to != edge || !whole || next > to {
            break;
        }
        let from = all.len();
        all.push_str(b);
        // the value of a name can have any character
        let named = || {
            (0..from).any(|i| {
                all.is_char_boundary(i)
                    && [key_value, flag]
                        .iter()
                        .any(|m| m(&all, i).is_some_and(|(keep, end)| keep < from && end > from))
            })
        };
        if !(a.bytes().last().is_some_and(ends) && b.bytes().next().is_some_and(starts) || named()) {
            all.truncate(from);
            break;
        }
        parts.push((from, low));
    }
    let Some(&(first, _)) = parts.get(1) else { return vec![] };
    let mut keys: Vec<Range<usize>> = vec![];
    // a private key's block is found over its lines as it is, and `wrapped` is for the last one
    for (_, m) in &PASSES[1..PASSES.len() - 1] {
        let mut i = 0;
        while let Some(c) = all[i..].chars().next().filter(|_| i < first) {
            let hit = m(&all, i);
            i = hit.map_or(i + c.len_utf8(), |(_, end)| end);
            keys.extend(hit.filter(|(_, end)| *end > first).map(|(keep, end)| keep..end));
        }
    }
    keys.into_iter().flat_map(|k| on(&parts, k)).collect()
}

/// The place of a key on each of its rows. Each of `parts` is a row's place in the joined text and in the untouched one.
fn on(parts: &[(usize, Range<usize>)], k: Range<usize>) -> Vec<Found> {
    let first = parts.partition_point(|(from, at)| from + at.len() <= k.start);
    let part = |(from, at): &(usize, Range<usize>)| {
        let (s, e) = (k.start.max(*from), k.end.min(from + at.len()));
        let at = (s < e).then(|| at.start + s - from..at.start + e - from)?;
        Some(Found { at, rest: s > k.start })
    };
    parts[first..]
        .iter()
        .take_while(|(from, _)| *from < k.end)
        .filter_map(part)
        .collect()
}

/// What [`placed`] finds in a command that a program broke into rows. A break may stand between two words, or cut one
/// where its row is full. Nothing tells the two apart, so each is tried, and the first word of the row under a whole
/// password may go with it.
fn wrapped(text: &str, rows: &[Range<usize>]) -> Vec<Found> {
    // each row without the line of a box that it shares with a row next to it
    let mut own: Vec<Range<usize>> = rows.to_vec();
    for (i, pair) in rows.windows(2).enumerate() {
        let (up, low) = inside(text, &pair[0], &pair[1]);
        own[i] = own[i].start.max(up.start)..own[i].end.min(up.end);
        own[i + 1] = low;
    }
    let width = |i: usize| text[rows[i].start..own[i].end.max(rows[i].start)].width();
    let holds = |i: usize| own.get(i).map_or("", |at| text.get(at.clone()).unwrap_or(""));
    let word = |i: usize| holds(i).split_whitespace().next().unwrap_or("");
    let full = |i: usize| !holds(i).is_empty() && !holds(i + 1).is_empty() && width(i + 1) <= width(i);
    let cut = |i: usize| full(i) && !word(i + 1).contains("://");
    let (mut all, mut parts) = (String::new(), vec![]);
    // with each full row taken for a cut one: the name of the program may be cut too
    let (mut cuts, mut of_cuts) = (String::new(), vec![]);
    for (i, row) in own.iter().enumerate() {
        let at = row.start..row.start + holds(i).len();
        parts.push((all.len(), at.clone()));
        of_cuts.push((cuts.len(), at));
        all.push_str(holds(i));
        cuts.push_str(holds(i));
        // no program breaks a row before a word that had room in it
        let room = i + 1 < rows.len() && width(i) + 1 + word(i + 1).width() <= width(i + 1);
        let ends = holds(i).is_empty() || holds(i + 1).is_empty() || holds(i).ends_with('\\') || room;
        let blank = if ends { '\n' } else { ' ' };
        all.push(blank);
        // the row above is no wider, or this one is not full
        let widest = i == 0 || width(i - 1) <= width(i);
        cuts.extend((!(cut(i) && widest)).then_some(blank));
    }
    let find = |all: &str, from: usize, cut: Option<usize>| {
        let (mut i, mut keys) = (from, vec![]);
        while let Some(c) = all[i..].chars().next().filter(|_| cut.is_none_or(|c| i < c)) {
            let hit = placed(all, i);
            i = hit.map_or(i + c.len_utf8(), |(_, end)| end);
            keys.extend(hit.filter(|(_, end)| cut.is_none_or(|c| *end > c)).map(|(keep, end)| keep..end));
        }
        keys
    };
    let mut found: Vec<Found> = find(&all, 0, None).into_iter().flat_map(|k| on(&parts, k)).collect();
    found.extend(find(&cuts, 0, None).into_iter().flat_map(|k| on(&of_cuts, k)));
    for i in (0..rows.len()).filter(|i| cut(*i)) {
        let cut = parts[i].0 + holds(i).len();
        let start = char_at(&all, cut.saturating_sub(BACK));
        let mut one = all[start..cut].to_string();
        let first = parts.partition_point(|(from, at)| from + at.len() <= start);
        let mut at: Vec<_> = (parts[first..=i].iter())
            .map(|(from, at)| {
                let gone = start.saturating_sub(*from);
                (from.saturating_sub(start), at.start + gone..at.end)
            })
            .collect();
        for (n, (_, place)) in parts.iter().enumerate().skip(i + 1).take(ROWS) {
            at.push((one.len(), place.clone()));
            one.push_str(holds(n));
            if holds(n).contains(char::is_whitespace) || width(n) != width(i) || !full(n) {
                break;
            }
        }
        // a flag and its value are two words, and a few more in quotes
        let words = one[..cut - start].rmatch_indices([' ', '\n']).nth(8).map_or(0, |(n, _)| n);
        found.extend(find(&one, words, Some(cut - start)).into_iter().flat_map(|k| on(&at, k)));
    }
    found
}

/// What two rows of `s` hold, each without the blanks around it and without the line of a box or a quote that both
/// have at the same side.
fn inside(s: &str, up: &Range<usize>, low: &Range<usize>) -> (Range<usize>, Range<usize>) {
    let bar = |c: &char| "│┃|▌▎▏".contains(*c);
    let text = |at: Range<usize>| {
        let t = &s[at.clone()];
        let from = at.start + t.len() - t.trim_start().len();
        from..from + t.trim().len()
    };
    let (mut a, mut b) = (text(up.clone()), text(low.clone()));
    if let Some(c) = s[a.clone()].chars().next().filter(bar).filter(|c| s[b.clone()].starts_with(*c)) {
        (a, b) = (text(a.start + c.len_utf8()..a.end), text(b.start + c.len_utf8()..b.end));
    }
    if let Some(c) = s[a.clone()].chars().next_back().filter(bar).filter(|c| s[b.clone()].ends_with(*c)) {
        (a, b) = (text(a.start..a.end - c.len_utf8()), text(b.start..b.end - c.len_utf8()));
    }
    (a, b)
}

/// The [`HIDDEN`] markers `after` has over `before`.
pub fn added(before: &str, after: &str) -> usize {
    after.matches(HIDDEN).count().saturating_sub(before.matches(HIDDEN).count())
}

fn run(s: &str, i: usize, f: impl Fn(u8) -> bool) -> usize {
    s.as_bytes()[i..].iter().take_while(|b| f(**b)).count()
}

fn tok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// `\bPREFIX[class]{min,}`
fn prefixed(s: &str, i: usize, prefix: &str, class: fn(u8) -> bool, min: usize) -> Option<(usize, usize)> {
    let starts = |i: usize| s[i..].starts_with(prefix) && boundary_before(s, i);
    // a start before this one in the same run read to the same end and found nothing. So each run is read once. This needs
    // every rule that refuses the first start of a run to refuse the later ones too, or a secret would show
    let again = || {
        let mut run = s[..i].char_indices().rev().take_while(|(_, c)| c.is_ascii() && class(*c as u8));
        run.any(|(k, _)| starts(k))
    };
    if !starts(i) || again() {
        return None;
    }
    let j = i + prefix.len();
    let r = run(s, j, class);
    (r >= min).then_some((i, j + r))
}

/// `-----BEGIN [A-Z ]*PRIVATE KEY-----` up to its END line, or to the end of
/// the text when the block is cut off: half a key is still a key.
fn pem(s: &str, i: usize) -> Option<(usize, usize)> {
    let armour = |at: usize, word: &str| -> Option<usize> {
        let j = at + 5 + word.len() + 1;
        if !s[at..].starts_with("-----") || !s[at + 5..].starts_with(word) || !s[j - 1..].starts_with(' ') {
            return None;
        }
        let r = run(s, j, |b| b.is_ascii_uppercase() || b == b' ');
        (s[j..j + r].ends_with("PRIVATE KEY") && s[j + r..].starts_with("-----")).then_some(j + r + 5)
    };
    let body = armour(i, "BEGIN")?;
    let end = s[body..]
        .match_indices("-----END ")
        .find_map(|(k, _)| armour(body + k, "END"))
        .unwrap_or(s.len());
    Some((i, end))
}

fn sk_ant(s: &str, i: usize) -> Option<(usize, usize)> {
    prefixed(s, i, "sk-ant-", tok, 10)
}

/// `\bsk-[A-Za-z0-9_-]{20,}`, but for plain words such as `sk-learn-tutorial-notebooks` (#998):
/// small letters alone, no word of 20 or more, and no value. A value follows `=` or `:` on its line,
/// with blanks, quotes, escaped ones too, brackets, the `>` of `=>`, or a shell's `$` or `-` between.
/// A random key has a digit or a capital in it; one made up by hand from plain words, with no `=` or
/// `:` before it, is missed.
fn sk(s: &str, i: usize) -> Option<(usize, usize)> {
    let word = |w: &str| w.len() < 20 && w.bytes().all(|b| b.is_ascii_lowercase());
    let opens = [' ', '\t', '"', '\'', '`', '\\', '(', '[', '{', '<', '>', '$', '-'];
    let value = || s[..i].trim_end_matches(opens).ends_with(['=', ':']);
    prefixed(s, i, "sk-", tok, 20).filter(|&(i, end)| !s[i..end].split(['-', '_']).all(word) || value())
}

fn github(s: &str, i: usize) -> Option<(usize, usize)> {
    ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
        .iter()
        .find_map(|p| prefixed(s, i, p, |b| b.is_ascii_alphanumeric(), 20))
        .or_else(|| prefixed(s, i, "github_pat_", |b| b.is_ascii_alphanumeric() || b == b'_', 20))
}

/// `\bAKIA[0-9A-Z]{16}\b`: exactly 16, so a longer run is not a key id.
fn akia(s: &str, i: usize) -> Option<(usize, usize)> {
    prefixed(s, i, "AKIA", |b| b.is_ascii_digit() || b.is_ascii_uppercase(), 16)?;
    let end = i + 4 + 16;
    boundary_at(s, end).then_some((i, end))
}

fn jwt(s: &str, i: usize) -> Option<(usize, usize)> {
    let (_, mut j) = prefixed(s, i, "eyJ", tok, 8)?;
    for min in [8, 4] {
        if !s[j..].starts_with('.') {
            return None;
        }
        let r = run(s, j + 1, tok);
        if r < min {
            return None;
        }
        j += 1 + r;
    }
    Some((i, j))
}

fn slack(s: &str, i: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    if !s[i..].starts_with("xox") || !b.get(i + 3).is_some_and(|c| b"abprs".contains(c)) || b.get(i + 4) != Some(&b'-') {
        return None;
    }
    prefixed(s, i, &s[i..i + 5], |b| b.is_ascii_alphanumeric() || b == b'-', 10)
}

/// A Coder session token: `\b[A-Za-z0-9]{10}-[A-Za-z0-9]{22}\b`, but for two words such as
/// `javascript-algorithmsandstructure` (#998): small letters alone, which 32 random letters and
/// digits are about once in 10^12.
fn coder(s: &str, i: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let alnum = |from: usize, n: usize| b.get(from..from + n).is_some_and(|w| w.iter().all(u8::is_ascii_alphanumeric));
    let end = i + 33;
    let shape = boundary_before(s, i) && alnum(i, 10) && b.get(i + 10) == Some(&b'-') && alnum(i + 11, 22) && boundary_at(s, end);
    (shape && !b[i..end].iter().all(|c| c.is_ascii_lowercase() || *c == b'-')).then_some((i, end))
}

const KEYS: [&str; 9] = [
    "password",
    "passwd",
    "pwd",
    "token",
    "secret",
    "api?key",
    "access?key",
    "private?key",
    "session?token",
];

/// A password that only its place tells. One pass for all of them, as each costs a look at every character.
fn placed(s: &str, i: usize) -> Option<(usize, usize)> {
    match s.as_bytes()[i] {
        b':' => address(s, i),
        b'-' => argument(s, i),
        b'a' | b'A' => basic(s, i),
        b'P' | b'S' | b'R' => variable(s, i),
        _ => None,
    }
}

/// The variables that a program reads its password from, where [`KEYS`] finds no word of its own in the name.
fn variable(s: &str, i: usize) -> Option<(usize, usize)> {
    let name = ["PGPASSWORD=", "SSHPASS=", "REDISCLI_AUTH="]
        .iter()
        .find(|n| s[i..].starts_with(**n) && boundary_before(s, i))?;
    let (from, to) = word_at(s, i + name.len());
    (from < to && &s[from..to] != HIDDEN).then_some((from, to))
}

/// How far back a program's name is looked for, and how far on the end of a user's name or of an address. Without an
/// end to it a long text would cost the square of its length.
const BACK: usize = 1000;
const AHEAD: usize = 2000;

/// The start of the character at byte `i`, or the end of `s`.
fn char_at(s: &str, i: usize) -> usize {
    (0..=i.min(s.len())).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0)
}

/// At most `n` bytes of `s` from `i` on.
fn ahead(s: &str, i: usize, n: usize) -> &str {
    &s[i..char_at(s, i.saturating_add(n))]
}

/// The user part of the address whose `://` is at `i`: what stands before the `@` of its host. After a `:` a `/` may be
/// in a password, so the last `@` counts and a part of the path may go too. A `/` before any `:`, or behind a port,
/// ends the host.
pub(crate) fn user_part(s: &str, i: usize) -> Option<Range<usize>> {
    let from = i + 3;
    let rest = ahead(s, from, AHEAD);
    // an address in quotes ends with them
    let scheme = s[..i].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "+.-".contains(c));
    let quote = scheme
        .chars()
        .next_back()
        .filter(|c| "\"'`<".contains(*c))
        .map(|c| if c == '<' { '>' } else { c });
    let end = rest.find(|c: char| c.is_whitespace() || Some(c) == quote);
    let word = &rest[..end.unwrap_or(rest.len())];
    let six = |w: &str| {
        w.split_once(']')
            .is_some_and(|(a, _)| a.bytes().all(|b| b.is_ascii_hexdigit() || b == b':'))
    };
    if word.strip_prefix('[').is_some_and(six) {
        return None;
    }
    let slash = word.find('/').unwrap_or(word.len());
    let host = match word[..slash].find(':') {
        None => slash,
        Some(c) => {
            let n = run(word, c + 1, |b| b.is_ascii_digit());
            let port = (1..=5).contains(&n) && word[c + 1 + n..].chars().next().is_none_or(|c| "/?#".contains(c));
            if port { c } else { word.len() }
        }
    };
    match word[..host].rfind('@') {
        Some(at) => Some(from..from + at),
        // a password that is longer than the look
        None if host == rest.len() && from + host < s.len() => Some(from..word_at(s, from).1),
        None => None,
    }
}

/// The password in an address: `https://name:x@host`, `redis://:x@host`.
fn address(s: &str, i: usize) -> Option<(usize, usize)> {
    if !s[i..].starts_with("://") || !s[..i].ends_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    let user = user_part(s, i)?;
    let keep = user.start + s[user.clone()].find(':')? + 1;
    (keep < user.end && &s[keep..user.end] != HIDDEN).then_some((keep, user.end))
}

/// A program whose arguments tell where its password stands.
#[derive(Clone, Copy, PartialEq)]
enum Program {
    /// `-u name:x`
    Curl,
    /// `-a name:x`
    Httpie,
    /// `-px`, as `-p x` is a prompt and a database
    Mysql,
    /// `-p x`
    Pass,
    /// `-a x`
    Redis,
    /// `-u user:group`
    Docker,
}

const PROGRAMS: [(&str, Program); 19] = [
    ("curl", Program::Curl),
    ("http", Program::Httpie),
    ("https", Program::Httpie),
    ("mysql", Program::Mysql),
    ("mysqldump", Program::Mysql),
    ("mysqladmin", Program::Mysql),
    ("mariadb", Program::Mysql),
    ("mariadb-dump", Program::Mysql),
    ("sshpass", Program::Pass),
    ("mongo", Program::Pass),
    ("mongosh", Program::Pass),
    ("mongodump", Program::Pass),
    ("mongorestore", Program::Pass),
    // of docker, podman and helm
    ("login", Program::Pass),
    ("redis-cli", Program::Redis),
    ("docker", Program::Docker),
    ("docker-compose", Program::Docker),
    ("podman", Program::Docker),
    ("nerdctl", Program::Docker),
];

/// The nearest of the programs `of` before `i` in its command. It may stand anywhere in it, as in `docker run curl`.
fn program(s: &str, i: usize, of: &[Program]) -> Option<Program> {
    let mut from = char_at(s, i.saturating_sub(BACK));
    // a `;` in an open quote is no end of the command
    let (mut one, mut two) = (false, false);
    for (n, b) in s.as_bytes()[from..i].iter().enumerate().rev() {
        let end = match b {
            b';' | b'|' | b'&' => true,
            b'\n' => !s[from..from + n].trim_end_matches('\r').ends_with('\\'),
            _ => false,
        };
        one ^= *b == b'\'';
        two ^= *b == b'"';
        if end && !one && !two {
            from += n + 1;
            break;
        }
    }
    // without its folder and the tag of an image
    fn name(w: &str) -> &str {
        let w = w.rsplit(['/', '(', '"', '\'', '`', '|', ';', '&']).next().unwrap_or("");
        w.split(':').next().unwrap_or("")
    }
    let mut ssh = false;
    let mut words = s[from..i]
        .split_whitespace()
        .rev()
        .filter(|w| !w.contains("://"))
        .map(name)
        .peekable();
    while let Some(w) = words.next() {
        // the flags behind the program that `sshpass` starts are not its own
        ssh |= ["ssh", "scp", "sftp", "rsync"].contains(&w);
        let other = w == "sshpass" && ssh || w == "login" && words.peek().is_some_and(|w| ["ssh", "auth"].contains(w));
        let known = PROGRAMS.iter().find(|(n, p)| n.len() == w.len() && *n == w && of.contains(p));
        if let Some((_, p)) = known.filter(|_| !other) {
            return Some(*p);
        }
    }
    None
}

/// A password that stands as a program's argument: after the name in `curl -u name:x`, or alone as in `mysql -px`.
/// Of a program that is not known, only `-u`, `--user` and `--proxy-user` are read.
fn argument(s: &str, i: usize) -> Option<(usize, usize)> {
    let starts = s[..i].chars().next_back().is_none_or(|c| c.is_whitespace() || "\"'(`".contains(c));
    if !starts {
        return None;
    }
    // the argument behind a flag that ends at `j`, a word of its own. A `\` may carry it to the next line
    let next = |j: usize| {
        let gap = ahead(s, j, BACK);
        let mut t = gap;
        loop {
            t = t.trim_start_matches([' ', '\t']);
            match t.strip_prefix("\\\n").or_else(|| t.strip_prefix("\\\r\n")) {
                Some(more) => t = more,
                None => break,
            }
        }
        (t.len() < gap.len() && !t.is_empty() && !t.starts_with('-')).then_some(j + gap.len() - t.len())
    };
    if let Some(j) = ["--user", "--proxy-user"]
        .iter()
        .find_map(|f| s[i..].starts_with(f).then_some(i + f.len()))
    {
        let at = if s[j..].starts_with('=') { j + 1 } else { next(j)? };
        return pair(s, i, at);
    }
    let flag = s[i + 1..].chars().next()?;
    let j = i + 2;
    let glued = || s[j..].chars().next().filter(|c| !c.is_whitespace()).map(|_| j);
    match flag {
        'p' | 'a' => {
            let of: &[Program] = match flag {
                'p' => &[Program::Mysql, Program::Pass],
                _ => &[Program::Redis, Program::Httpie],
            };
            next(j).or_else(glued)?;
            let at = match program(s, i, of)? {
                Program::Mysql => glued()?,
                Program::Pass => next(j).or_else(glued)?,
                Program::Redis => next(j)?,
                _ => return pair(s, i, next(j)?),
            };
            // `-p3306:3306` is a port of a container with the name of the program
            let digits = run(s, at, |b| b.is_ascii_digit() || b":.".contains(&b));
            let port = s[at..at + digits].contains(':') && s[at + digits..].chars().next().is_none_or(char::is_whitespace);
            if port || s[at..].starts_with(HIDDEN) {
                return None;
            }
            let (from, to) = word_at(s, at);
            (from < to).then_some((from, to))
        }
        _ => {
            // curl takes flags that have no value in one word with this one: `-sSu name:x`, `-uname:x`
            let j = i + 1 + run(ahead(s, i + 1, 20), 0, |b| b"sSfkLivgGIjnNOaJ#0123456".contains(&b));
            if !s[j..].starts_with(['u', 'U']) {
                return None;
            }
            match next(j + 1) {
                Some(at) if j == i + 1 && flag == 'u' => pair(s, i, at),
                at => {
                    program(s, i, &[Program::Curl])?;
                    pair(s, i, at.unwrap_or(j + 1))
                }
            }
        }
    }
}

/// The password of the `name:x` at `at`, an argument of the flag at `i`. But for curl and httpie, what looks like the
/// ids of a user and a group, a time's format or a path on a host stays.
fn pair(s: &str, i: usize, at: usize) -> Option<(usize, usize)> {
    let quoted = s[at..].starts_with(['"', '\'']);
    let from = at + usize::from(quoted);
    let quote = s[at..].chars().next().filter(|_| quoted);
    let near = ahead(s, from, AHEAD);
    let colon = near.find(|c: char| c == ':' || c == '\n' || Some(c) == quote || !quoted && c.is_whitespace())?;
    let (name, keep) = (&near[..colon], from + colon + 1);
    let x = s[from + colon..].strip_prefix(':')?;
    let ends = |x: &str| x.chars().next().is_none_or(|c| c.is_whitespace() || "\"'`)".contains(c));
    if ends(x) && !x.starts_with(['"', '\'']) || Some(x.chars().next()?) == quote || x.starts_with(HIDDEN) {
        return None;
    }
    if program(s, i, &[Program::Curl, Program::Httpie]).is_none() {
        let digits = run(x, 0, |b| b.is_ascii_digit());
        let ids = name.bytes().all(|b| b.is_ascii_digit()) && digits > 0 && ends(&x[digits..]);
        let same = || x.strip_prefix(name).is_some_and(ends) && program(s, i, &[Program::Docker]).is_some();
        if ids || name.starts_with('+') || x.starts_with('/') || same() {
            return None;
        }
    }
    // the whole argument is in quotes, or the password alone may be
    Some(if quoted { (keep, word_at(s, at).1) } else { word_at(s, keep) })
}

/// `Authorization: Basic x`, a name and a password in base64.
fn basic(s: &str, i: usize) -> Option<(usize, usize)> {
    let j = ci(s, i, "authorization").filter(|_| boundary_before(s, i))?;
    let skip = |j: usize| j + run(s, j, |b| b" \t\"':=\\".contains(&b));
    let k = ci(s, skip(j), "basic")?;
    let keep = k + run(s, k, |b| b == b' ');
    let end = keep + run(s, keep, |b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b));
    (skip(j) > j && keep > k && end - keep >= 4).then_some((keep, end))
}

/// A key word joined to a prefix by `_`: `DB_PASSWORD`, `MY_API_KEY` (#468). `_` is
/// a word character, so the word boundary missed it; `-` and `.` are not, so
/// `x-api-key` and `db.password` were already caught.
fn joined(s: &str, i: usize) -> bool {
    s[..i].ends_with('_')
}

/// A key word that starts a camelCase hump: `myApiKey`, `dbPassword` (#600).
fn camel(s: &str, i: usize) -> bool {
    let up = s[i..].starts_with(|c: char| c.is_ascii_uppercase());
    up && s[..i].ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Where a quoted value ends: at its closing quote, or at the line's end when it
/// has none. A quote after an odd run of backslashes is escaped and does not
/// close it; after an even run (`\\"`) it does (review-534 on #606).
fn quoted_len(body: &str, q: char) -> usize {
    let mut slashes = 0;
    for (k, c) in body.char_indices() {
        if c == '\n' || (c == q && slashes % 2 == 0) {
            return k;
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
    }
    body.len()
}

/// `bearer x` and `token = x` style pairs: the name stays, the value goes. A key
/// word starts at a word boundary, after a `_` that joins it to a prefix, or at
/// a camelCase hump; `=` or `:` must follow it, a closing quote between allowed
/// (JSON's `"password":`), so `password_hint` and `passwordHint` stay. A quoted
/// value is hidden inside its quotes, whole, to the line's end if unclosed.
///
/// The tradeoff (#593, #600): recall over precision. A name in code that is
/// only named for a secret loses what follows it too: `user_password: String,`
/// hides `String,`. Two gaps stay, decided: a key word first in a name
/// (`PASSWORD_DB=`, as `password_hint =` must stay) and one joined with no
/// separator (`mypassword=`, as `OLDPWD=` is a folder).
fn key_value(s: &str, i: usize) -> Option<(usize, usize)> {
    let at_word = boundary_before(s, i);
    if !at_word && !joined(s, i) && !camel(s, i) {
        return None;
    }
    let keep = if let Some(j) = ci(s, i, "bearer").filter(|_| at_word) {
        let k = skip_ws(s, j);
        (k > j).then_some(k)?
    } else {
        let j = KEYS.iter().find_map(|k| ci(s, i, k))?;
        let j = if s[j..].starts_with(['"', '\'']) { j + 1 } else { j };
        let j = skip_ws(s, j);
        if !s[j..].starts_with(['=', ':']) {
            return None;
        }
        skip_ws(s, j + 1)
    };
    value(s, keep)
}

/// A command's flag named for a secret, and the word after it: `--db-password x` (#3119). The word stays when
/// it is a flag itself or already hidden, or when the key word is in a flag's value, as in `--grep=token x`.
fn flag(s: &str, i: usize) -> Option<(usize, usize)> {
    if !boundary_before(s, i) && !joined(s, i) && !camel(s, i) {
        return None;
    }
    let j = KEYS.iter().find_map(|k| ci(s, i, k))?;
    let keep = j + run(s, j, |b| b == b' ');
    if keep == j {
        return None;
    }
    // the key word ends its word here, so each word is looked back over once
    let before = s[..i].rsplit(char::is_whitespace).next()?;
    let word = before.starts_with("--") && !before.contains('=') && !s[keep..].starts_with('-') && !s[keep..].starts_with(HIDDEN);
    word.then(|| value(s, keep))?
}

/// The value at `keep`, unless it is too short for a secret.
fn value(s: &str, keep: usize) -> Option<(usize, usize)> {
    let (from, to) = word_at(s, keep);
    (s[from..to].chars().count() >= 4).then_some((from, to))
}

/// The word at `keep`, or what its quotes hold.
fn word_at(s: &str, keep: usize) -> (usize, usize) {
    match s[keep..].chars().next() {
        // a quoted value: inside its quotes, whole
        Some(q @ ('"' | '\'')) => (keep + 1, keep + 1 + quoted_len(&s[keep + 1..], q)),
        _ => {
            let word = s[keep..].chars().take_while(|c| !c.is_whitespace());
            let len: usize = word.map(char::len_utf8).sum();
            (keep, keep + len)
        }
    }
}
