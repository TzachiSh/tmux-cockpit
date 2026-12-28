//! Secrets blanked before a screen leaves the box. Hand-matched so the crate
//! takes no regex dependency; each matcher mirrors one of type-panel's patterns.
use super::{boundary_at, boundary_before, ci, skip_ws};

pub const HIDDEN: &str = "[hidden]";

/// A match at `i`: the text in `i..keep` survives, `keep..end` becomes [`HIDDEN`].
type Matcher = fn(&str, usize) -> Option<(usize, usize)>;

/// One pass per pattern, in order, like successive `re.subn` calls: a later
/// pattern sees the earlier markers, which is why `sk-ant-` goes before `sk-`.
/// Each has its secret's kind in words, for a warning that must not show the secret.
const PASSES: [(&str, Matcher); 10] = [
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
];

/// The text with every secret replaced, and how many were.
pub fn redact(text: &str) -> (String, usize) {
    let mut n = 0;
    let mut s = text.to_string();
    for (_, m) in PASSES {
        s = pass(&s, &mut n, m);
    }
    (s, n)
}

/// The kind of each secret [`redact`] would hide in `text`, in words.
pub fn kinds(text: &str) -> Vec<&'static str> {
    let mut s = text.to_string();
    let mut found = vec![];
    for (kind, m) in PASSES {
        let new = pass(&s, &mut 0, m);
        // a marker behind `password:` matches too, and there is nothing left to hide
        if new != s && !found.contains(&kind) {
            found.push(kind);
        }
        s = new;
    }
    found
}

/// [`redact`] for text from outside the code (#936): the raw text, then the text
/// cleaned (`action::sanitize`), then that again. Neither pass alone is enough.
/// A direction control inside a key cuts it into runs too short to match, and
/// only the cleaned text joins them; one between a word and a key is the
/// boundary the matchers need, and only the raw text has it. A key split after
/// its first run already matched has its head hidden by the first pass, and
/// [`absorb`] hides the tail the cleaning would join to the marker. A key
/// both glued and split by such controls is missed by both passes. The count is
/// the first pass's and the markers the second adds, so a key the first hid,
/// matched again as `token=[hidden]`, is not counted twice.
pub fn redact_clean(text: &str) -> (String, usize) {
    let (raw, n) = redact(text);
    let (clean, _) = redact(&super::action::sanitize(&absorb(&raw)));
    let added = added(&raw, &clean);
    (clean, n + added)
}

/// The raw text with the tail of each split key dropped: after a [`HIDDEN`]
/// marker, characters the cleaning drops and the key characters behind them,
/// as often as they alternate. Text right after a marker, with nothing the
/// cleaning drops between, stays: it was there before the key was hidden.
fn absorb(s: &str) -> String {
    let dropped = |c: char| super::action::sanitize(c.encode_utf8(&mut [0; 4])).is_empty();
    let (mut out, mut rest) = (String::with_capacity(s.len()), s);
    while let Some(k) = rest.find(HIDDEN) {
        out.push_str(&rest[..k + HIDDEN.len()]);
        rest = &rest[k + HIDDEN.len()..];
        loop {
            let gone: usize = rest.chars().take_while(|&c| dropped(c)).map(char::len_utf8).sum();
            if gone == 0 {
                break;
            }
            rest = &rest[gone + run(rest, gone, tok)..];
        }
    }
    out + rest
}

/// The [`HIDDEN`] markers `after` has over `before`.
pub fn added(before: &str, after: &str) -> usize {
    after.matches(HIDDEN).count().saturating_sub(before.matches(HIDDEN).count())
}

fn pass(s: &str, n: &mut usize, m: Matcher) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(c) = s[i..].chars().next() {
        if let Some((keep, end)) = m(s, i) {
            out.push_str(&s[i..keep]);
            out.push_str(HIDDEN);
            *n += 1;
            i = end;
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

fn run(s: &str, i: usize, f: impl Fn(u8) -> bool) -> usize {
    s.as_bytes()[i..].iter().take_while(|b| f(**b)).count()
}

fn tok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// `\bPREFIX[class]{min,}`
fn prefixed(s: &str, i: usize, prefix: &str, class: fn(u8) -> bool, min: usize) -> Option<(usize, usize)> {
    if !s[i..].starts_with(prefix) || !boundary_before(s, i) {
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

/// The value at `keep`, a word or what its quotes hold, unless it is too short for a secret.
fn value(s: &str, keep: usize) -> Option<(usize, usize)> {
    let (from, to) = match s[keep..].chars().next() {
        // a quoted value: inside its quotes, whole
        Some(q @ ('"' | '\'')) => (keep + 1, keep + 1 + quoted_len(&s[keep + 1..], q)),
        _ => {
            let word = s[keep..].chars().take_while(|c| !c.is_whitespace());
            let len: usize = word.map(char::len_utf8).sum();
            (keep, keep + len)
        }
    };
    (s[from..to].chars().count() >= 4).then_some((from, to))
}
