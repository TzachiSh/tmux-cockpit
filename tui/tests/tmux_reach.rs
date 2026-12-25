//! Which test binaries run a real tmux, and that each goes through the helpers'
//! check first (#1066). cargo's runner clears the caller's TMUX, TMUX_PANE and
//! TMUX_COCKPIT_DIR for a test binary and gives it a TMUX_TMPDIR of its own;
//! `fake::checked_tmux` refuses a binary started without them. A binary that
//! runs tmux and never reaches that check would run unrefused by hand from
//! inside a tmux session.
mod fake;

use std::path::{Path, PathBuf};

/// The text of every Rust string literal in `src`, `\n` read as a new line: plain, byte, C
/// and raw ones, as [`lit_at`] reads them. Comments and char literals are skipped.
fn literals(src: &str) -> Vec<(usize, String)> {
    let (mut out, mut i) = (vec![], 0);
    while i < src.len() {
        match lit_at(src, i) {
            Some((Lit::Str { raw }, start, end, next)) => {
                let t = &src[start..end];
                out.push((start, if raw { t.to_string() } else { unescape(t) }));
                i = next;
            }
            Some((_, _, _, next)) => i = next,
            None => i += src[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    out
}

/// A cooked literal's text with `\n` a new line and any other escape its next char.
fn unescape(t: &str) -> String {
    let (mut out, mut cs) = (String::new(), t.chars());
    while let Some(c) = cs.next() {
        match (c, c == '\\') {
            (_, true) => out.extend(cs.next().map(|e| if e == 'n' { '\n' } else { e })),
            (c, false) => out.push(c),
        }
    }
    out
}

/// What a comment or literal at byte `i` of `src` is.
enum Lit {
    Comment,
    Char,
    Str { raw: bool },
}

/// The comment or literal that starts at byte `i` of `src`, read as rustc reads it (#1110),
/// or `None` for code: its kind, where its text starts and ends, and where code resumes. A
/// `//` comment runs to its line's end and a `/* */` one nests. A char or byte-char literal
/// is one char or one escape between quotes, so a lifetime is not one. A raw string starts
/// at an `r`, `br` or `cr` that continues no word, and its hashes must end at a quote, so
/// `r#type` is an identifier. A plain, byte or C string ends at its first unescaped quote.
fn lit_at(src: &str, i: usize) -> Option<(Lit, usize, usize, usize)> {
    let b = src.as_bytes();
    let at = |j: usize| b.get(j).copied();
    match b[i] {
        b'/' if at(i + 1) == Some(b'/') => {
            let end = src[i..].find('\n').map_or(b.len(), |n| i + n);
            Some((Lit::Comment, i, end, end))
        }
        b'/' if at(i + 1) == Some(b'*') => {
            let (mut depth, mut j) = (0, i);
            while j < b.len() {
                let two = &b[j..b.len().min(j + 2)];
                depth += (two == b"/*") as i32 - (two == b"*/") as i32;
                j += if two == b"/*" || two == b"*/" { 2 } else { 1 };
                if depth == 0 {
                    break;
                }
            }
            Some((Lit::Comment, i, j, j))
        }
        b'\'' => {
            let c = src[i + 1..].chars().next()?;
            let after = i + 1 + c.len_utf8();
            let end = match c {
                '\\' => after + 1 + src.get(after + 1..)?.find('\'')?,
                _ if at(after) == Some(b'\'') => after,
                _ => return None,
            };
            Some((Lit::Char, i + 1, end, end + 1))
        }
        b'r' | b'b' | b'c' if !word(b, i) => {
            let r = if b[i] == b'r' { i } else { i + 1 };
            let hashes = b.get(r + 1..)?.iter().take_while(|&&c| c == b'#').count();
            if at(r) != Some(b'r') || at(r + 1 + hashes) != Some(b'"') {
                return None;
            }
            let close = format!("\"{}", "#".repeat(hashes));
            let start = r + 2 + hashes;
            let end = src[start..].find(&close).map_or(b.len(), |n| start + n);
            Some((Lit::Str { raw: true }, start, end, b.len().min(end + close.len())))
        }
        b'"' => {
            let mut j = i + 1;
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let end = j.min(b.len());
            Some((Lit::Str { raw: false }, i + 1, end, b.len().min(end + 1)))
        }
        _ => None,
    }
}

/// Whether the byte before `i` continues a word, as in `br"` or `for"`.
fn word(b: &[u8], i: usize) -> bool {
    i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')
}

/// Whether a literal at `at` in `src`, with text `t`, names a real tmux to run:
/// `tmux` alone as a program (not a path part given to `join`), an argv that
/// starts with it (a COCKPIT_TMUX value), or a line of a script that runs it,
/// `tmux` and a word after an optional `exec`.
fn runs_tmux(src: &str, at: usize, t: &str) -> bool {
    let before = src[..at - 1].trim_end();
    let program = t == "tmux" && !before.ends_with("join(");
    let line = |l: &str| {
        let l = l.trim_start();
        let l = l.strip_prefix("exec ").unwrap_or(l).trim_start();
        let arg = |c: char| c.is_ascii_lowercase() || c == '-' || c == '"';
        l.strip_prefix("tmux ").is_some_and(|rest| rest.starts_with(arg))
    };
    let shell = t.contains('\n') && t.lines().flat_map(|l| l.split([';', '|', '&'])).any(line);
    program || t.starts_with("tmux -") || shell
}

/// The files a test binary's root `root` is built from: itself, and each
/// module it loads by `mod <name>;`, with or without `#[path = ...]`.
fn crate_files(root: &Path) -> Vec<PathBuf> {
    let dir = root.parent().unwrap();
    let src = std::fs::read_to_string(root).unwrap();
    let mut files = vec![root.to_path_buf()];
    let mut path = None;
    for l in src.lines().map(str::trim) {
        if let Some(p) = l.strip_prefix("#[path = \"").and_then(|p| p.strip_suffix("\"]")) {
            path = Some(dir.join(p));
        } else if let Some(m) = l.strip_prefix("mod ").and_then(|m| m.strip_suffix(';')) {
            files.push(path.take().unwrap_or_else(|| dir.join(m).join("mod.rs")));
        }
    }
    files
}

/// `fake/mod.rs`, read apart: every tmux it runs goes through its own
/// `checked_tmux` first, so its text would name each binary that loads it.
const FAKE: &str = "fake/mod.rs";

/// What a binary's files say when they reach the check: a call to it, or the
/// rig server whose start makes it.
const CHECKS: [&str; 2] = ["fake::checked_tmux(", "fake::Server::new("];

/// Binaries the scan names that run no real tmux, each with why.
const ALLOWED: [(&str, &str); 1] = [(
    "transcript.rs",
    "writes a stub named tmux and runs it by its path, through COCKPIT_TMUX",
)];

// --- the code of a source file, comments and literals blanked, for the scans ---

/// `src` with its comments and the insides of its string and char literals blanked, as
/// [`lit_at`] reads them, so a scan of what the code declares and calls meets no word of a
/// message or a row's table.
fn code_of(src: &str) -> String {
    let (mut out, mut i) = (String::new(), 0);
    while i < src.len() {
        if let Some((_, _, _, next)) = lit_at(src, i) {
            out.push(' ');
            i = next;
        } else {
            let c = src[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Every `.rs` file under `dir`, named by its path under `top`, `/` between the parts.
fn rust_files(top: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
        if e.is_dir() {
            rust_files(top, &e, out);
        } else if e.extension().is_some_and(|x| x == "rs") {
            let name = e.strip_prefix(top).unwrap().to_string_lossy().replace('\\', "/");
            out.push((name, e));
        }
    }
}

/// Set in the child of [`the_product_refuses_a_plain_tmux_bound_for_the_callers_server`]:
/// that row then makes the product's read once and ends.
const PRODUCT_READ: &str = "COCKPIT_TEST_PRODUCT_READ";

/// How many calls the product's agent list read (`data::tmux`) made, in a child of row `me`
/// started by hand as a bare start is, no TMUX, TMUX_TMPDIR, COCKPIT_TMUX or
/// COCKPIT_TEST_TMUX_GUARD (so a debug build's own keying is on), then `set`, and
/// two stubs first on PATH that record each call and open no socket: `tmux`, and `stub`.
fn product_reads(s: &Path, me: &str, set: &[(&str, &str)]) -> usize {
    let path = format!("{}:{}", s.display(), std::env::var("PATH").unwrap_or_default());
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    for v in ["TMUX", "TMUX_TMPDIR", "COCKPIT_TMUX", "COCKPIT_TEST_TMUX_GUARD"] {
        c.env_remove(v);
    }
    c.args(["--exact", me]).env("PATH", path.as_str());
    c.env(PRODUCT_READ, "1")
        .envs(set.iter().copied())
        .stdin(std::process::Stdio::null());
    let out = c.output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{out:?}");
    let mut calls = 0;
    for f in ["tmux.calls", "stub.calls"] {
        calls += std::fs::read_to_string(s.join(f)).unwrap_or_default().lines().count();
        let _ = std::fs::remove_file(s.join(f));
    }
    calls
}

/// A case of the row below: its name, what its child has set, and the calls it wants.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], usize);

/// #1089: under test the product's own tmux call refuses a plain `tmux` that would reach the
/// caller's server, by TMUX or as the default socket in /tmp, and reads it as no value. It
/// still runs the runner's case, a `-L` server, a stub, and any tmux with the guard lifted.
#[test]
fn the_product_refuses_a_plain_tmux_bound_for_the_callers_server() {
    if std::env::var_os(PRODUCT_READ).is_some() {
        let glob = cockpit_tui::data::tmux(&["show-option", "-gqv", "@cockpit_agents_glob"]);
        assert_eq!(glob, None);
        return;
    }
    let tag = format!("cockpit-product-read-{}", std::process::id());
    let s = fake::Scratch::fresh(std::env::temp_dir().join(tag));
    for name in ["tmux", "stub"] {
        fake::write_exec(&s.0.join(name), "#!/bin/sh\necho \"$*\" >> \"$0.calls\"\nexit 1\n");
    }
    let (dir, none) = (s.0.display().to_string(), s.0.join("none").display().to_string());
    let cases: [Case; 9] = [
        ("the runner's: TMUX unset, a TMUX_TMPDIR folder", &[("TMUX_TMPDIR", &dir)], 1),
        ("no TMUX_TMPDIR, a debug build with no variable", &[], 0),
        ("no TMUX_TMPDIR, COCKPIT_TEST_TMUX_GUARD=1", &[("COCKPIT_TEST_TMUX_GUARD", "1")], 0),
        ("a TMUX_TMPDIR that is no folder", &[("TMUX_TMPDIR", &none)], 0),
        ("TMUX set", &[("TMUX_TMPDIR", &dir), ("TMUX", "/elsewhere/default,1,0")], 0),
        ("a -L server, no TMUX_TMPDIR", &[("COCKPIT_TMUX", "tmux -L cockpit-read")], 1),
        ("a -S socket, no TMUX_TMPDIR", &[("COCKPIT_TMUX", "tmux -S /nowhere-1089/s")], 1),
        ("a stub by another name, no TMUX_TMPDIR", &[("COCKPIT_TMUX", "stub")], 1),
        ("the guard lifted, no TMUX_TMPDIR", &[("COCKPIT_TEST_TMUX_GUARD", "0")], 1),
    ];
    let me = "the_product_refuses_a_plain_tmux_bound_for_the_callers_server";
    let got: Vec<_> = cases.iter().map(|(n, set, _)| (*n, product_reads(&s.0, me, set))).collect();
    assert_eq!(got, cases.map(|(n, _, want)| (n, want)));
}

/// Set in the child of [`the_board_is_told_once_that_a_read_was_refused`] to what it
/// wants: `refused` or `ran`.
const PRODUCT_NOTE: &str = "COCKPIT_TEST_PRODUCT_NOTE";

/// The footer row of the board, `w` columns wide, showing `note` over no agents, as a
/// board whose reads were refused draws it (#1089).
fn footer_at(note: &str, w: u16) -> String {
    let th = cockpit_tui::theme::Theme::fixed();
    let v = cockpit_tui::board::View {
        panes: &[],
        pvs: &[],
        th: &th,
        sel: 0,
        top: 0,
        active: "",
        note: Some(note),
        help: None,
        stale: None,
        lost: false,
        never: false,
        cause: None,
        list: None,
        confirm: None,
        poll_err: "",
    };
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 8)).unwrap();
    t.draw(|f| cockpit_tui::board::render(f, f.area(), &v)).unwrap();
    let b = t.backend().buffer();
    (0..w).map(|x| b[(x, 7)].symbol()).collect()
}

/// Set in the child of [`push_and_the_tile_previews_send_the_callers_server_nothing`]: which
/// product path it starts.
const PRODUCT_PATH: &str = "COCKPIT_TEST_PRODUCT_PATH";

// --- #1132: the environment written only through the lock's token ---

/// How many `extern` blocks `code` declares, of any ABI: an `extern` word whose next
/// token, past the ABI string that [`code_of`] blanks, is `{`.
fn extern_blocks(code: &str) -> usize {
    let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    code.match_indices("extern")
        .filter(|(at, _)| !id(code[..*at].chars().last()))
        .filter(|(at, _)| code[at + "extern".len()..].trim_start().starts_with('{'))
        .count()
}
