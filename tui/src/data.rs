//! tmux and transcript reads. `Pane`'s contract is "data::Pane" in docs/contributing/tui-code.md.
// the one rule for a pane that runs Claude Code (#1359)
pub mod agentid;
pub mod agents;
// the owner's accounts, their config folders (#1601, #1814)
pub(crate) mod accounts;
pub mod fleet;
// the board's transcript fold (#492)
mod activein;
mod fold;
pub mod gitsafe;
pub mod info;
pub mod sessions;
// the subagent tree (#313)
pub mod subagents;
pub mod transcript;
// the one rule for a pane's work folder (#1343)
pub mod workdir;
use workdir::Candidates;

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::process::{Command, ExitStatus};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Claude Code's config dir for the variables `cfg`, CLAUDE_CONFIG_DIR, and `home`, HOME: `cfg`
/// when set and not empty, its bytes as they are, UTF-8 or not; else `<home>/.claude` when `home`
/// is set and not empty ([`config_dir_in`]); else none. The one rule for the transcript reader,
/// the panel's deny list (#1428) and an account's dir, as scripts/lib/claudedir.sh's
/// `claude_cfg_dir` is for the shell (#1425). One table of cases pins the two (#1623).
pub(crate) fn config_dir_for(cfg: Option<&std::ffi::OsStr>, home: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    match (cfg.filter(|c| !c.is_empty()), home.filter(|h| !h.is_empty())) {
        (Some(c), _) => Some(std::path::PathBuf::from(c)),
        (None, Some(h)) => Some(config_dir_in(std::path::Path::new(h))),
        (None, None) => None,
    }
}

/// Claude Code's config dir when CLAUDE_CONFIG_DIR names one, [`config_dir_for`] with no home.
/// `None` is Claude Code's default, `~/.claude`.
pub(crate) fn claude_config_dir() -> Option<std::path::PathBuf> {
    config_dir_for(std::env::var_os("CLAUDE_CONFIG_DIR").as_deref(), None)
}

/// Claude Code's default config dir, `~/.claude`, [`config_dir_for`] with no CLAUDE_CONFIG_DIR:
/// that of a pane whose hooks saw no `CLAUDE_CONFIG_DIR` (#1601). None without a HOME, as the
/// hook finds none then (#1623).
pub(crate) fn default_config_dir() -> Option<std::path::PathBuf> {
    config_dir_for(None, std::env::var_os("HOME").as_deref())
}

/// Claude Code's default config dir under the home folder `home`: `<home>/.claude`. The one rule
/// for the board's own dir, a pane's and the account `main`'s (#1814).
pub(crate) fn config_dir_in(home: &std::path::Path) -> std::path::PathBuf {
    let mut d = home.as_os_str().to_owned();
    d.push("/.claude");
    d.into()
}

/// The config dir of the account a pane's `@cockpit_cfg` names, by [`config_dir_for`]: the
/// value itself, or for an empty one Claude Code's default under `home`; `None` when that needs
/// a home and there is none.
pub(crate) fn account_dir(cfg: &str, home: Option<&str>) -> Option<std::path::PathBuf> {
    config_dir_for(Some(std::ffi::OsStr::new(cfg)), home.map(std::ffi::OsStr::new))
}

pub fn tmux_argv() -> Vec<String> {
    split_tmux_argv(std::env::var("COCKPIT_TMUX").ok().as_deref())
}

/// The argv a COCKPIT_TMUX value names, `None` (unset or not UTF-8) being plain `tmux`, then
/// `-u`. A tmux client that is not UTF-8 prints every control character and non-ASCII byte of
/// its answer as `_`, so the `\u{1f}` between the fields splits nothing and a name loses its
/// letters. tmux takes a client as UTF-8 when TMUX is set, as in a pane or `run-shell`, or
/// when the first of LC_ALL, LC_CTYPE and LANG that is set names UTF-8; `-u` makes it so for
/// a binary run from a login shell, cron or a container in the C locale. A blank value stays
/// empty: no program.
fn split_tmux_argv(value: Option<&str>) -> Vec<String> {
    let mut argv: Vec<String> = value.unwrap_or("tmux").split_whitespace().map(String::from).collect();
    if !argv.is_empty() {
        argv.push("-u".into());
    }
    argv
}

/// `None` on a spawn failure or non-zero exit: "no tmux" is not "no agents".
/// A blank COCKPIT_TMUX names no program, so it is a spawn failure too, and
/// so is a call `refuses` turns down.
pub fn tmux(args: &[&str]) -> Option<String> {
    tmux_said(args).ok()
}

/// [`tmux`] with tmux's own words when it fails: its stderr, trimmed, for a call that ran and
/// exited non-zero; [`TmuxError::Unreachable`] when nothing ran (a spawn failure, a blank
/// COCKPIT_TMUX, a call [`refuses`] turns down); [`TmuxError::NoAnswer`] past [`TMUX_WAIT`].
pub(crate) fn tmux_said(args: &[&str]) -> Result<String, TmuxError> {
    let argv = tmux_argv();
    said_unless(refuses(&argv), &argv, args)
}

/// [`tmux_on`] on `argv`, or [`TmuxError::Unreachable`] when [`refuses`] turned it down
/// (`refused`), so no tmux runs.
fn said_unless(refused: bool, argv: &[String], args: &[&str]) -> Result<String, TmuxError> {
    if refused {
        return Err(TmuxError::Unreachable);
    }
    tmux_on(argv, args)
}

/// The global tmux option `name` as [`global_options`] reads it: its value, empty when unset.
pub(crate) fn global_option(name: &str) -> Result<String, String> {
    Ok(global_options(&[name])?.remove(0))
}

/// The global tmux options `names`, read in one tmux call (#2119), by [`options_and_reads`] with
/// no pane read: one `show-options -g` with no name, every line's end checked (#2608), and an
/// answer with no record at all is `tmux gave no <names>: no option record`.
pub(crate) fn global_options(names: &[&str]) -> Result<Vec<String>, String> {
    Ok(options_and_reads("option read", names, None, &[]).map_err(|f| f.why)?.0)
}

/// The global tmux options `names` and, on `pane` when there is one, the answer to each format of
/// `reads`, all in one tmux call (#2119, #2112): when there are names, one `show-options -g -F`
/// with no name argument and the [`option_record`] of `#{option_name}`, so every global option's
/// record names its option, then for each read `display-message -p -t` with the format after its
/// key ([`READ_KEY`] and its place) and `\x1f`. No name argument, because tmux expands one as a
/// format, and a cut there prints no record, which would read as unset (#2608). One value a name,
/// in the order asked, empty for one that is unset, which has no record, and one answer a read, as
/// `display-message` prints it, from its key to the next read's key or the end, so a value in it
/// may hold a newline. When tmux does not answer, or its answer holds a second record of a name
/// asked for before the first key, the error is `tmux gave no <names>: <tmux's words, or that
/// line>` ([`tmux_said`]); when it holds no record at all before the first key, which real tmux
/// never answers to `show-options -g`, it is `tmux gave no <names>: no option record`. When a
/// read's key is missing, it is `tmux gave no answer to the pane read of <pane>`. Each read's
/// format and each option's record end in [`READ_END`], which the answer gives back without, and
/// every line's end is checked: one whose end is not whole was cut, and the error is `tmux cut
/// the pane read of <pane>` (#2414) or `tmux cut the option read of <names>` (#2596, #2608), all
/// the names asked, as a cut line may have lost its name. A cut line, a cut read and a missing key
/// are what tmux's format time limit leaves, so the whole call is made again by [`reread`], up to
/// [`READ_TRIES`] calls in all, each answer read whole on its own, never joined to the records of
/// an earlier one (#2704); a third cut is the error. Nothing to read makes no call: tmux with no
/// command at all is new-session. With the values and the answers comes how many tmux calls were
/// made, each try one (#2699). `label` names the read in the log's line for each cut answer
/// ([`reread`]), with `pane`. A fault comes with its [`Kind`]: [`Kind::Cut`] for a third cut,
/// [`Kind::Refused`] for a record no cut prints, [`Kind::NoAnswer`] for a tmux killed past
/// [`TMUX_WAIT`], [`Kind::NoServer`] for a tmux whose words say no server runs, by [`no_server`],
/// and [`Kind::Failed`] for any other.
pub(crate) fn options_and_reads(
    label: &str,
    names: &[&str],
    pane: Option<&str>,
    reads: &[&str],
) -> Result<(Vec<String>, Vec<String>, u32), Fault> {
    let reads = pane.map(|p| (p, reads)).filter(|(_, r)| !r.is_empty());
    if names.is_empty() && reads.is_none() {
        return Ok((vec![], vec![], 0));
    }
    let gave = |e: &str| format!("tmux gave no {}: {e}", names.join(", "));
    let mut argv: Vec<String> = vec![];
    if !names.is_empty() {
        argv.extend([
            "show-options".into(),
            "-g".into(),
            "-F".into(),
            format!("{}{READ_END}", option_record("#{option_name}")),
        ]);
    }
    let keys: Vec<String> = (0..reads.map_or(0, |(_, r)| r.len())).map(|i| format!("{READ_KEY}{i}")).collect();
    if let Some((pane, formats)) = reads {
        for (key, format) in keys.iter().zip(formats) {
            if !argv.is_empty() {
                argv.push(";".into());
            }
            argv.extend([
                "display-message".into(),
                "-p".into(),
                "-t".into(),
                pane.into(),
                format!("{key}\u{1f}{format}{READ_END}"),
            ]);
        }
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let of = reads.map_or("", |(p, _)| p);
    let parse = |out: &str| -> Result<(Vec<String>, Vec<String>), Parsed> {
        let (head, answers) =
            split_reads(out, &keys).ok_or_else(|| Parsed::Cut(format!("tmux gave no answer to the pane read of {of}")))?;
        let answers = answers
            .iter()
            .map(String::as_str)
            .map(read_whole)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Parsed::Cut(format!("tmux cut the pane read of {of}")))?;
        let values = records(head, names).map_err(|fault| match fault {
            RecordFault::Stray(line) => Parsed::Bad(gave(&format!("{line:?}"))),
            RecordFault::Empty => Parsed::Bad(gave("no option record")),
            RecordFault::Cut => Parsed::Cut(format!("tmux cut the option read of {}", names.join(", "))),
        })?;
        Ok((values, answers))
    };
    reread(&argv, label, pane, parse)
        .map(|((values, answers), calls)| (values, answers, calls))
        .map_err(|e| match e {
            Reread::Tmux(e @ TmuxError::NoAnswer) => Fault {
                kind: Kind::NoAnswer,
                why: gave(&e.to_string()),
            },
            Reread::Tmux(TmuxError::Failed(said)) if no_server(&said) => Fault {
                kind: Kind::NoServer,
                why: gave(&said),
            },
            Reread::Tmux(e) => Fault::from(gave(&e.to_string())),
            Reread::Cut(why) => Fault { kind: Kind::Cut, why },
            Reread::Bad(why) => Fault { kind: Kind::Refused, why },
        })
}

/// The most calls [`reread`] makes for one read (#2704).
pub(crate) const READ_TRIES: u32 = 3;

/// What a read says when tmux cut `what` at each of [`READ_TRIES`] reads: the one place its words
/// and their count are (#2747).
pub(crate) fn cut_words(what: &str) -> String {
    format!("tmux cut the {what} three times")
}

const _: () = assert!(READ_TRIES == 3, "cut_words says three");

/// How [`reread`]'s `parse` read one answer it could not take.
pub(crate) enum Parsed {
    /// Cut by tmux's format time limit, so the read is made again: what to say if every try is.
    Cut(String),
    /// Any other fault, said at once.
    Bad(String),
}

/// How a hook's fault came about, as the hook's line in the log names it (#2699): one fixed word
/// each but [`Kind::Failed`] ([`Kind::word`]), so the line holds none of the fault's own words,
/// which can name a pane or a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Every try's answer was cut ([`Reread::Cut`]).
    Cut,
    /// tmux was killed past [`TMUX_WAIT`] ([`TmuxError::NoAnswer`]).
    NoAnswer,
    /// An answer held a record no cut prints ([`Reread::Bad`]).
    Refused,
    /// No tmux server runs on the socket. tmux's words are the only sign, read by [`no_server`]
    /// as layout's start read does: its client exits 1 for this and for a command that fails.
    NoServer,
    /// Any other fault.
    Failed,
}

impl Kind {
    /// The kind's word in the log's line after `failed`, none for [`Kind::Failed`], which the
    /// line's `failed` already says.
    pub(crate) fn word(self) -> Option<&'static str> {
        match self {
            Kind::Cut => Some("cut"),
            Kind::NoAnswer => Some("no answer"),
            Kind::Refused => Some("refused"),
            Kind::Failed | Kind::NoServer => None,
        }
    }
}

/// A hook's fault: `why`, the words the client is shown, and its [`Kind`], the word the log keeps
/// (#2699). Words with no kind of their own are [`Kind::Failed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fault {
    pub(crate) kind: Kind,
    pub(crate) why: String,
}

impl From<String> for Fault {
    fn from(why: String) -> Fault {
        Fault { kind: Kind::Failed, why }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// Why [`reread`] gave no value.
pub(crate) enum Reread {
    /// The tmux call failed ([`tmux_said`]).
    Tmux(TmuxError),
    /// Every try's answer was cut: the last cut's words.
    Cut(String),
    /// A fault [`Parsed::Bad`] names.
    Bad(String),
}

/// tmux's answer to `args`, taken by `parse`, the call made again while `parse` finds the answer
/// cut by tmux's format time limit (FORMAT_TIME_LIMIT, 100 ms of real time, `format_check_time` in
/// tmux's format.c): a stall on a busy machine cuts a read with no fault of its own, and a cut read
/// the hook gives up on leaves a pane's state as it was until a later hook, which after a turn's
/// last tool never comes (#2704). At most [`READ_TRIES`] calls. Each answer is parsed whole on its
/// own, never joined to an earlier one, so no value is put together from two moments. A failed
/// call or a fault that is no cut ends it at once: a stuck server costs one wait, not three. The
/// value comes with how many calls were made (#2699). Each cut answer writes one line in the log
/// ([`cut_line`]), with the caller's `label` for the read and its `pane`, so a caller passes both:
/// the hook's read is `hook read` and [`global_options`]'s `option read`, each [`pane_listing`]
/// caller names its listing, and each of layout's ended reads names its own.
pub(crate) fn reread<T>(
    args: &[&str],
    label: &str,
    pane: Option<&str>,
    parse: impl Fn(&str) -> Result<T, Parsed>,
) -> Result<(T, u32), Reread> {
    reread_by(tmux_said, args, label, pane, parse)
}

/// [`reread`], each call made by `call` in place of [`tmux_said`]: a layout command reads tmux
/// through its world, which a test stands in for (#2747).
pub(crate) fn reread_by<T>(
    call: impl Fn(&[&str]) -> Result<String, TmuxError>,
    args: &[&str],
    label: &str,
    pane: Option<&str>,
    parse: impl Fn(&str) -> Result<T, Parsed>,
) -> Result<(T, u32), Reread> {
    let mut cut = String::new();
    for calls in 1..=READ_TRIES {
        let out = call(args).map_err(Reread::Tmux)?;
        match parse(&out) {
            Ok(v) => return Ok((v, calls)),
            Err(Parsed::Cut(why)) => {
                cut_line(label, pane, calls);
                cut = why
            }
            Err(Parsed::Bad(why)) => return Err(Reread::Bad(why)),
        }
    }
    Err(Reread::Cut(cut))
}

/// The log's line for the `n`th cut answer of `label`'s read on `pane`, `-` for none (#2699):
/// `tmux cut <label> <pane>, try <n> of 3`, and on the last [`cut_words`] of the label and the pane,
/// `tmux cut the <label> <pane> three times`. Fixed words, so it holds nothing tmux printed. The
/// one writer of these lines: [`reread_by`] and the state write's check (`panestate::settle`).
pub(crate) fn cut_line(label: &str, pane: Option<&str>, n: u32) {
    let p = pane.unwrap_or("-");
    if n < READ_TRIES {
        log(&format!("tmux cut {label} {p}, try {n} of {READ_TRIES}"));
    } else {
        log(&cut_words(&format!("{label} {p}")));
    }
}

/// The end of each pane read's format and each option's record in [`options_and_reads`] (#2414,
/// #2596), of each of a layout command's lone reads (`layout::ended_read`, #2747): the save's server
/// read, `layout last` and the restore's start read of one pane (`pane_read`, #2701), of each row
/// of a listing read through [`rows_by`] (the restore's sessions, #2746), and of each row of the
/// pane listing ([`pane_listing_by`]: the poller's, #2700, and the restore's of its session around
/// each window or pane it makes, #2746), and of each row of the login window's buffer listing
/// (`fleet::drop_token_buffers`, #2785): `\x1f` and the server's pid, a global format
/// (`format_cb_pid` in tmux's format.c) that tmux fills for any target, a pane that is gone too, as
/// display-message takes `-t` with CMD_FIND_CANFAIL. Once tmux's format time limit
/// (FORMAT_TIME_LIMIT, 100 ms, `format_check_time`) trips, the rest of the read is lost: the
/// answer stops short, or what is left of it comes back empty (#707, #1450). Either way a read cut
/// anywhere ends with no pid, where a gone pane leaves only the pane's own fields empty, so a cut
/// read is read again ([`reread`]) and a gone pane's is not.
pub(crate) const READ_END: &str = "\u{1f}#{pid}";

/// Every pane but cockpit's own popups (#1248), one row of `fields` split by `sep` per pane: the
/// one listing of all panes for a layout save, the poller, the check of which pane runs a session
/// (`resume::panes`), the sweep's list of config dirs, goto's and msg's list ([`pane_dirs`]) and
/// the accounts' ([`agents_on`]) (#2718), `label` naming the listing in the log's line for each
/// cut answer ([`reread`]). [`NOT_POPUP`] is the row's first field and
/// [`READ_END`] its end, and both are taken off. A row without its end was cut by tmux's format
/// time limit, and the whole listing is read again ([`reread`]). The popup
/// test is a field, not a `-f` filter: tmux expands a filter apart from the row, so one the time
/// limit cut drops the pane's row whole, and a one-pane listing comes back empty, as if no pane
/// were there (cmd-list-panes.c, tmux 3.8). No line is no pane, and an empty line is a row cut
/// before its first field. A row split at a newline would read as cut at each read, for as long as
/// its pane lives, so every field that can hold one turns it into a space in its format, as
/// [`FIELDS`]' do: an option keeps the value it was set to. tmux 3.8 keeps none in a name, a title
/// or a command (`clean_name` in tmux.c).
/// `panestate::sweep`'s list of marked panes stays off it: its `-f` is the marked-pane test, not
/// the popup test, so a cut filter only leaves a pane to the next sweep. A row cut short is skipped,
/// or meets `gone`'s guard, which clears only on a test read whole in the server
/// (`panestate::guard_whole`). Its fields, the pane, [`GLOB_FIELD`], `@cockpit_claude_pid` and the
/// command, hold no newline.
pub(crate) fn pane_listing(label: &str, fields: &str, sep: char) -> Result<Vec<String>, Reread> {
    pane_listing_by(tmux_said, label, &["-a"], fields, sep)
}

/// [`pane_listing`] of the panes `list-panes` with `scope` lists (`-a` every pane), each read
/// made by `call` ([`reread_by`]) and each cut answer a line in the log with `label` (#2699): a
/// restore lists the panes of the session it writes to (`-s -t`) through its world, around each
/// pane it makes (`restore::make`, #2746).
pub(crate) fn pane_listing_by(
    call: impl Fn(&[&str]) -> Result<String, TmuxError>,
    label: &str,
    scope: &[&str],
    fields: &str,
    sep: char,
) -> Result<Vec<String>, Reread> {
    let fmt = format!("{NOT_POPUP}{sep}{fields}{READ_END}");
    let mut args = vec!["list-panes"];
    args.extend(scope);
    args.extend(["-F", fmt.as_str()]);
    reread_by(call, &args, label, None, |out| shown_rows(out, sep)).map(|(rows, _)| rows)
}

/// Each row of `list`, a tmux listing of `fields` and [`READ_END`] made by `call`
/// ([`reread_by`]), without its end: `restore::sessions`, the listing of sessions read through its
/// world (#2746). A row without its end was cut by tmux's format time limit, and the whole listing
/// is read again, each cut answer a line in the log with `label` (#2699); a third cut is
/// [`Reread::Cut`] with [`cut_words`] of `what`.
pub(crate) fn rows_by(
    call: impl Fn(&[&str]) -> Result<String, TmuxError>,
    list: &[&str],
    fields: &str,
    label: &str,
    what: &str,
) -> Result<Vec<String>, Reread> {
    let fmt = format!("{fields}{READ_END}");
    let mut args = list.to_vec();
    args.extend(["-F", fmt.as_str()]);
    let parse = |out: &str| ended_rows(out, || Parsed::Cut(cut_words(what))).map(|rows| rows.into_iter().map(String::from).collect());
    reread_by(call, &args, label, None, parse).map(|(rows, _)| rows)
}

/// Each row of `out`, a listing whose rows end in [`READ_END`], without its end ([`unended`]):
/// the one place that tells a listing's row whole but the login window's buffer listing, which
/// keeps the whole rows of a cut answer and so calls [`unended`] itself (#2785). A row without its
/// end is `cut()`.
fn ended_rows(out: &str, cut: impl Fn() -> Parsed) -> Result<Vec<&str>, Parsed> {
    out.lines().map(|line| unended(line).ok_or_else(&cut)).collect()
}

/// [`pane_listing`]'s parse of tmux's answer `out`: each row without its popup test and its end
/// ([`ended_rows`]), a popup's left out.
fn shown_rows(out: &str, sep: char) -> Result<Vec<String>, Parsed> {
    let mut rows = Vec::new();
    let cut = || Parsed::Cut("tmux cut the pane listing".into());
    for line in ended_rows(out, cut)? {
        let (shown, row) = line.split_once(sep).ok_or_else(cut)?;
        if shown == "1" {
            rows.push(row.to_string());
        }
    }
    Ok(rows)
}

/// A pane read's answer, from [`split_reads`] or a lone `display-message` (`layout::ended_read`),
/// without its [`READ_END`] ([`unended`]), and the line's newline. None for a cut read.
pub(crate) fn read_whole(answer: &str) -> Option<String> {
    unended(answer.strip_suffix('\n').unwrap_or(answer)).map(|body| format!("{body}\n"))
}

/// `text` without its [`READ_END`]: up to its last `\x1f`. None when what follows that `\x1f` is
/// not a pid, all digits, as a cut read or record leaves it empty, or when there is no `\x1f`.
pub(crate) fn unended(text: &str) -> Option<&str> {
    let (body, pid) = text.rsplit_once('\u{1f}')?;
    (!pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())).then_some(body)
}

/// The key a pane read's answer starts with in [`options_and_reads`]'s answer, before its place and
/// `\x1f`. No option's name is one: theirs start with `@`.
const READ_KEY: &str = "read";

/// `out` split at each of `keys`, each at a line's start and followed by `\x1f`, in order: what comes
/// before the first, and each answer, from after its key's `\x1f` to the next key's line or the end.
/// None when a key is not there.
fn split_reads<'a>(out: &'a str, keys: &[String]) -> Option<(&'a str, Vec<String>)> {
    let mut at: Vec<(usize, usize)> = Vec::new();
    let mut from = 0;
    for k in keys {
        let tag = format!("{k}\u{1f}");
        let start = if from == 0 && out.starts_with(&tag) {
            0
        } else {
            from + out[from..].find(&format!("\n{tag}"))? + 1
        };
        at.push((start, start + tag.len()));
        from = start + tag.len();
    }
    let head = at.first().map_or(out, |(start, _)| &out[..*start]);
    let answers = at
        .iter()
        .enumerate()
        .map(|(i, (_, body))| out[*body..at.get(i + 1).map_or(out.len(), |(next, _)| *next)].to_string())
        .collect();
    Some((head, answers))
}

/// One record of `show-options -F` for the option read under `key`: the key, `\x1f`, and the
/// option's value with each newline made a `\x1f`, so no value splits into a record of its own.
fn option_record(key: &str) -> String {
    format!("{key}\u{1f}#{{s/\n/\u{1f}/:option_value}}")
}

/// The value of each of `names` in `out`, the head of [`options_and_reads`]'s answer before the
/// first read's key: one `show-options -g` with no name, as a name argument cut by tmux prints no
/// record (#2608). A record is the option's name, `\x1f`, and the value, ended like a pane read
/// ([`unended`]); a record of a name not asked for is skipped, and a name with no record is empty.
/// Every line's end is checked, so a cut cannot pass as unset. Err is the first fault: no line at
/// all when names were asked, as tmux always has global options to print, a line whose end is not
/// a pid, an empty one too, which was cut, or a second record of a name asked for.
fn records(out: &str, names: &[&str]) -> Result<Vec<String>, RecordFault> {
    let mut values: Vec<Option<String>> = vec![None; names.len()];
    if out.is_empty() {
        return if names.is_empty() { Ok(vec![]) } else { Err(RecordFault::Empty) };
    }
    let body = out.strip_suffix('\n').unwrap_or(out);
    // split, not lines: lines would take a value's trailing \r off with the newline
    for line in body.split('\n') {
        let record = unended(line).ok_or(RecordFault::Cut)?;
        let Some((i, v)) = record
            .split_once('\u{1f}')
            .and_then(|(k, v)| Some((names.iter().position(|n| *n == k)?, v)))
        else {
            continue;
        };
        if values[i].is_some() {
            return Err(RecordFault::Stray(line.to_string()));
        }
        values[i] = Some(v.to_string());
    }
    Ok(values.into_iter().map(Option::unwrap_or_default).collect())
}

/// Why [`records`] read no values.
#[derive(Debug, PartialEq, Eq)]
enum RecordFault {
    /// The line that is a second record of a name asked for.
    Stray(String),
    /// A line whose end came back cut: it may have lost its name.
    Cut,
    /// No line at all when names were asked: real tmux always prints its global options.
    Empty,
}

pub(crate) const UNREACHABLE: &str = "tmux is not reachable";

/// Whether tmux's words say no server runs on the socket: `no server running on <socket>`
/// when its folder is there, `error connecting to <socket> (No such file or directory)` when
/// it is not, as after a reboot cleared /tmp (tmux next-3.9). Any other failure is not this.
/// These words are the only sign: tmux's client prints them and exits 1, as it does for a command
/// that fails (`client_main`, <https://github.com/tmux/tmux/blob/3.5a/client.c#L291-L299>), and
/// tmux(1) names no exit status that tells the two apart (#2374).
pub(crate) fn no_server(said: &str) -> bool {
    said.starts_with("no server running on ") || (said.starts_with("error connecting to ") && said.ends_with("(No such file or directory)"))
}

/// Whether a tmux on `argv` is refused here (`reaches_callers_tmux`), for every
/// product path that runs tmux: this one, push's wait loop and the board's tile
/// previews. The first refusal is recorded for [`guard_note`] and logged.
pub(crate) fn refuses(argv: &[String]) -> bool {
    let refused = reaches_callers_tmux(argv);
    if refused && !REFUSED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log("COCKPIT_TEST_TMUX_GUARD: tmux refused, a plain tmux with TMUX set or no TMUX_TMPDIR folder");
    }
    refused
}

/// Whether `refuses` turned a call down, and whether [`guard_note`] has said so.
static REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The line the board shows once a read was refused (#1089), once per run: the way
/// out first, so a narrow pane still shows it, then the refusal in the basket's words.
/// `None` before a refusal and after the first time.
pub fn guard_note() -> Option<&'static str> {
    use std::sync::atomic::Ordering::Relaxed;
    let first = REFUSED.load(Relaxed) && !TOLD.swap(true, Relaxed);
    first.then_some("COCKPIT_TEST_TMUX_GUARD=0 to lift: no private tmux in COCKPIT_TMUX (-L or -S); reads refused")
}

/// Under the basket's test guard (`basket::guarded`, off in a release build run
/// outside cargo): whether `argv` is a plain `tmux`, no `-L` or `-S`, that would
/// reach the caller's own server, by TMUX or as the default socket, which tmux
/// 3.8 puts in /tmp when TMUX_TMPDIR names no folder. cargo's runner hands a
/// test binary TMUX unset and a TMUX_TMPDIR folder of its own (#1066); a binary
/// started without it is refused here, whichever test reads and in whatever
/// order, where a check in each test missed one (#1089).
fn reaches_callers_tmux(argv: &[String]) -> bool {
    use std::path::Path;
    if !crate::basket::guarded() {
        return false;
    }
    let plain = argv.first().is_some_and(|p| Path::new(p).file_name().is_some_and(|n| n == "tmux"));
    let socket = argv.iter().any(|a| a == "-L" || a == "-S");
    let folder = std::env::var_os("TMUX_TMPDIR").is_some_and(|d| Path::new(&d).is_dir());
    plain && !socket && (std::env::var_os("TMUX").is_some() || !folder)
}

/// #2364: how long [`tmux_ran`] waits for tmux. tmux answers a list-panes in ms, and the board
/// shows "tmux is not answering" once a read has taken `HUNG` (board.rs), 3 s. The board's reads
/// wait for no git scan, so 2 s here fits under the card. A one-shot read (`--json`, `--rows`,
/// `info`) shows no card, and takes up to 2 s here plus [`GIT_WAIT`], 1 s, for its git scans.
/// Past 2 s the server is stuck, not slow.
pub(crate) const TMUX_WAIT: Duration = Duration::from_secs(2);

/// Why a tmux call ([`tmux_ran`], [`tmux_said`]) failed. Its Display is the text callers show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TmuxError {
    /// The call ran past [`TMUX_WAIT`] and was killed.
    NoAnswer,
    /// No tmux ran: a spawn failure, a blank COCKPIT_TMUX, or a call [`refuses`] turns down
    /// (#2374). Its Display is [`UNREACHABLE`].
    Unreachable,
    /// A tmux that ran and failed, in its words: tmux's own, or how it exited.
    Failed(String),
}

impl std::fmt::Display for TmuxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TmuxError::NoAnswer => f.write_str(&no_answer(None)),
            TmuxError::Unreachable => f.write_str(UNREACHABLE),
            TmuxError::Failed(said) => f.write_str(said),
        }
    }
}

/// #2378: a fleet read that gave no panes ([`list_fleet`]). Its Display is the line the board's
/// card names it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFail {
    /// A tmux call that failed: its command word and how.
    Call { word: String, err: TmuxError },
    /// A listing with no call that failed: tmux cut it at each read, in [`listing_why`]'s words
    /// (#2718).
    Listing(String),
}

impl std::fmt::Display for ReadFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadFail::Call { word, err } => match err {
                TmuxError::NoAnswer => f.write_str(&no_answer(Some(word))),
                TmuxError::Unreachable => write!(f, "tmux {word} failed: {UNREACHABLE}"),
                TmuxError::Failed(said) => write!(f, "tmux {word} failed: {said}"),
            },
            ReadFail::Listing(why) => f.write_str(why),
        }
    }
}

/// The words for a tmux call killed at [`TMUX_WAIT`]: `tmux did not answer in 2 s`, or with the
/// call's word (#2378) `tmux did not answer list-panes in 2 s`.
fn no_answer(word: Option<&str>) -> String {
    let s = TMUX_WAIT.as_secs();
    match word {
        Some(w) => format!("tmux did not answer {w} in {s} s"),
        None => format!("tmux did not answer in {s} s"),
    }
}

/// The command word of a tmux call's args: the first, empty for none.
fn call_word<S: AsRef<str>>(args: &[S]) -> &str {
    args.first().map_or("", <S as AsRef<str>>::as_ref)
}

/// A caller whose own error is text takes [`TmuxError`]'s Display.
impl From<TmuxError> for String {
    fn from(e: TmuxError) -> String {
        e.to_string()
    }
}

/// #2695: why a tmux write ([`tmux_write_said`]) is not known to have landed. Its Display is the
/// text callers show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// tmux did not answer the call, whose command word this is, in [`TMUX_WAIT`]. A write the
    /// server took before the kill still lands ([`tmux_ran`]), so it may still be made.
    Late(String),
    /// The write was not made: tmux's words for its refusal, why no tmux ran, or
    /// `COCKPIT_READONLY is set`.
    Refused(String),
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WriteError::Late(word) => write!(f, "{}; it may still do it", no_answer(Some(word))),
            WriteError::Refused(said) => f.write_str(said),
        }
    }
}

impl WriteError {
    /// This error with the caller's own `refused` words, given tmux's, when the write was not
    /// made, and as it is when tmux did not answer, as the write may still land.
    pub fn map_refused(self, refused: impl FnOnce(String) -> String) -> WriteError {
        match self {
            WriteError::Late(_) => self,
            WriteError::Refused(said) => WriteError::Refused(refused(said)),
        }
    }

    /// The line a caller says for a write that failed: [`map_refused`](Self::map_refused)'s
    /// Display.
    pub fn refused_as(self, refused: impl FnOnce(String) -> String) -> String {
        self.map_refused(refused).to_string()
    }

    /// The line a caller says for a failed write of `what`, an option or what it holds: `what`
    /// and this error when tmux did not answer, as the write may still land (#2695), and
    /// `refused`'s words, given tmux's, when it was not made.
    pub fn named_as(self, what: &str, refused: impl FnOnce(String) -> String) -> String {
        match self {
            WriteError::Late(_) => format!("{what}: {self}"),
            WriteError::Refused(said) => refused(said),
        }
    }
}

/// A caller whose own error is text takes [`WriteError`]'s Display.
impl From<WriteError> for String {
    fn from(e: WriteError) -> String {
        e.to_string()
    }
}

/// `tmux` on a given argv: the program is `c[0]`, so an empty argv spawns nothing. It runs
/// under [`bounded`](crate::panel::capture::bounded) for up to [`TMUX_WAIT`]. Past that the
/// client is killed with its group, tui.log gets the command's first word and no more of its
/// argv, and the call fails, as for a server that is gone. A write tmux took before the kill
/// still lands, so [`tmux_write_said`] says it may still be made ([`WriteError::Late`]).
/// Within the wait it hands back how tmux ended, whatever the exit: its status, its stdout and
/// its stderr. The tile previews (board.rs, #2369) read the stdout of a failed exit too.
pub(crate) fn tmux_ran<S: AsRef<str>>(c: &[String], args: &[S]) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), TmuxError> {
    use crate::panel::capture::{ErrOut, Unended, bounded, ended, unwaited};
    let no_tmux = || TmuxError::Unreachable;
    let Some(prog) = c.first() else { return Err(no_tmux()) };
    let mut cmd = Command::new(prog);
    cmd.args(&c[1..]).args(args.iter().map(<S as AsRef<str>>::as_ref));
    let g = bounded(cmd, ErrOut::Piped).map_err(|_| no_tmux())?;
    match ended(g, Instant::now() + TMUX_WAIT) {
        Ok(ran) => Ok(ran),
        Err(Unended::Late) => {
            log(&format!("{}, killed", no_answer(Some(call_word(args)))));
            Err(TmuxError::NoAnswer)
        }
        Err(Unended::WaitFailed(e)) => Err(TmuxError::Failed(unwaited("tmux", &e))),
    }
}

/// [`tmux_ran`] as text: its stdout when tmux exits 0, else tmux's own words, or its exit.
fn tmux_on(c: &[String], args: &[&str]) -> Result<String, TmuxError> {
    let (st, out, err) = tmux_ran(c, args)?;
    if st.success() {
        return Ok(String::from_utf8_lossy(&out).into_owned());
    }
    let said = String::from_utf8_lossy(&err).trim().to_string();
    Err(TmuxError::Failed(match st.code() {
        _ if !said.is_empty() => said,
        Some(code) => format!("tmux exited {code}"),
        None => "tmux was killed by a signal".into(),
    }))
}

pub fn readonly() -> bool {
    std::env::var_os("COCKPIT_READONLY").is_some_and(|v| !v.is_empty())
}

/// The only tmux write path, so `COCKPIT_READONLY` needs a single guard. `None` under
/// it, as for a failed call: a caller that needs the write to land says so itself.
pub fn tmux_write(args: &[&str]) -> Option<String> {
    tmux_write_said(args).ok()
}

/// #2774: one tmux call that sets each of `sets` on pane `pane`, an option and its value, or
/// unsets it for `None`, each written twice with `-q`. tmux expands an option's name as a
/// format, and its format time limit can cut that name to "", which fails the set; without `-q`
/// the failure drops the rest of the call (cmd-queue.c, `cmdq_remove_sequence`). One call takes
/// at most one cut, so one copy of each lands. The rule: a set that must land goes through this,
/// before any plain set in the call, as a cut on a plain set drops what follows it.
/// `hook::session::calls` puts its sets that hold a path after its doubled ones, once and plain,
/// and says why. `-q` also hides a pane that is gone, so a caller that must know the write landed
/// reads the options back (`layout::pane_read`), as accounts switch does. `hook::session::calls`
/// says why it does not.
pub(crate) fn twice_q<'a>(pane: &'a str, sets: &[(&'a str, Option<&'a str>)]) -> Vec<&'a str> {
    let mut args = Vec::new();
    for &(opt, value) in sets {
        for _ in 0..2 {
            if !args.is_empty() {
                args.push(";");
            }
            match value {
                Some(v) => args.extend(["set-option", "-pq", "-t", pane, opt, v]),
                None => args.extend(["set-option", "-pqu", "-t", pane, opt]),
            }
        }
    }
    args
}

/// [`tmux_write`] with why it failed: [`WriteError::Late`] when tmux did not answer in
/// [`TMUX_WAIT`], else [`WriteError::Refused`] with tmux's own words ([`tmux_said`]), or
/// `COCKPIT_READONLY is set` under that guard.
pub(crate) fn tmux_write_said(args: &[&str]) -> Result<String, WriteError> {
    if readonly() {
        return Err(WriteError::Refused("COCKPIT_READONLY is set".into()));
    }
    tmux_said(args).map_err(|e| match e {
        TmuxError::NoAnswer => WriteError::Late(call_word(args).to_string()),
        e => WriteError::Refused(e.to_string()),
    })
}

/// [`tmux_write`], its answer dropped.
pub fn tmux_set(args: &[&str]) {
    let _ = tmux_write(args); // best effort: a failed unpublish is not actionable
}

/// #291: past this, `tui.log` becomes `tui.log.1` by [`roll`] (one generation kept). A hook trace
/// file is held to it too (`hook::plan::Dir::cap`, #2119).
pub const LOG_CAP: u64 = 1 << 20;

/// `f`, open for append at `path`, while it holds `cap` bytes or fewer. Past `cap`, `path` moves
/// to its name with `.1` added, over the one there, and `open`, the caller's own open with its
/// flags, gives the new file. One fstat per call, on the fd already open. The inode check keeps
/// two writers that both see a full file from rotating twice: the second would move the first
/// one's fresh file over the full `.1`. A move or a reopen that fails keeps `f`.
pub(crate) fn roll(f: File, path: &std::path::Path, cap: u64, open: impl FnOnce() -> std::io::Result<File>) -> File {
    if let Ok(m) = f.metadata()
        && m.len() > cap
    {
        let mut dot1 = path.as_os_str().to_owned();
        dot1.push(".1");
        let rotated =
            std::fs::metadata(path).is_ok_and(|n| n.ino() == m.ino() && n.dev() == m.dev()) && std::fs::rename(path, dot1).is_ok();
        if rotated && let Ok(g) = open() {
            return g;
        }
    }
    f
}

/// One line in the log COCKPIT_LOG names, after its stamp, the microseconds since 1970; nothing
/// with none set. A folder that is not there is made on the line's first open, with the umask's
/// mode as `mkdir -p` makes it, since lib/xdg.sh's tui_log only spells the path (#2699). Any
/// failure writes nothing and is not said.
pub fn log(s: &str) {
    let Ok(p) = std::env::var("COCKPIT_LOG") else { return };
    let open = || OpenOptions::new().append(true).create(true).open(&p);
    let f = match open() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let _ = std::path::Path::new(&p).parent().map(std::fs::create_dir_all);
            open()
        }
        f => f,
    };
    let Ok(f) = f else { return };
    let mut f = roll(f, std::path::Path::new(&p), LOG_CAP, open);
    let us = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    // one write(2) on an O_APPEND fd: lines from several processes never interleave. The text is
    // escaped as restore::escaped escapes it, so a path or a reason that breaks a line stays on its
    // event's line (#2024).
    let _ = f.write_all(format!("{us} {}\n", crate::layout::restore::escaped(s)).as_bytes());
}

/// #2544: the one line a list read logs ([`log`]) for the `n` rows it dropped because a tmux id
/// in them breaks its rule ([`crate::board::is_pane_id`], [`crate::board::is_window_id`],
/// [`sessions::is_sid`]), and none when it dropped none. `read` names the read, its caller's word
/// and the tmux command, as `fleet list-panes`.
pub(crate) fn skipped_rows(read: &str, n: usize) {
    match n {
        0 => {}
        1 => log(&format!("{read}: skipped 1 row whose ids are not tmux ids")),
        n => log(&format!("{read}: skipped {n} rows whose ids are not tmux ids")),
    }
}

/// #2544: whether a FIELDS row's pane id keeps [`crate::board::is_pane_id`]'s rule and its window id
/// [`crate::board::is_window_id`]'s. A row that breaks either names no pane: the board's fetch
/// ([`list_fleet`]) and the panes on an account ([`agents_on`]) drop it and count it.
fn row_ids_ok(f: &[&str]) -> bool {
    crate::board::is_pane_id(f[Field::Id.i()]) && crate::board::is_window_id(f[Field::Win.i()])
}

/// A server option that a thread keeps once a read answered (#1709). A read that failed keeps
/// nothing: inside a [`ReadPass`] the pass's later uses take that failure without asking tmux
/// again, and the next pass, or any use outside a pass, reads again (#2371). Kept as a value, it
/// would stay until the board restarts.
struct KeptOption<T> {
    name: &'static str,
    /// The value of tmux's text. It takes the option's name first, for what it logs.
    value: fn(&str, &str) -> T,
    kept: std::cell::RefCell<Option<T>>,
    /// whether a failed read was logged: a tmux that stays away logs one line, not one per call
    logged: std::cell::Cell<bool>,
    /// the [`ReadPass`] whose read got no answer, 0 for none
    unanswered: std::cell::Cell<u64>,
}

impl<T> KeptOption<T> {
    const fn new(name: &'static str, value: fn(&str, &str) -> T) -> Self {
        KeptOption {
            name,
            value,
            kept: std::cell::RefCell::new(None),
            logged: std::cell::Cell::new(false),
            unanswered: std::cell::Cell::new(0),
        }
    }

    /// Hands `look` the value, read first when none is kept, or `None` when that read fails or
    /// a read earlier in this [`ReadPass`] got no answer (#2371). Only the first failure is
    /// logged.
    fn with_value<R>(&self, look: impl FnOnce(Option<&T>) -> R) -> R {
        let pass = PASS.get();
        let unanswered = pass != 0 && self.unanswered.get() == pass;
        if self.kept.borrow().is_none() && !unanswered {
            let t0 = Instant::now();
            let read = tmux(&["show-option", "-gqv", self.name]);
            OPTION_TIME.set(OPTION_TIME.get() + t0.elapsed());
            match read {
                Some(read) => *self.kept.borrow_mut() = Some((self.value)(self.name, &read)),
                None => {
                    self.unanswered.set(pass);
                    if !self.logged.replace(true) {
                        log(&format!("{} could not be read", self.name));
                    }
                }
            }
        }
        look(self.kept.borrow().as_ref())
    }
}

thread_local! {
    /// #2371: the [`ReadPass`] this thread is in, 0 outside one.
    static PASS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// #2371: how many passes this thread has begun, so each pass has a number of its own.
    static PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// #2876: how long this thread's [`KeptOption`] reads have taken, for a fetch's [`Parts`].
    static OPTION_TIME: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// #2371: one read of every pane's row, from [`ReadPass::begin`] until the guard drops. A
/// [`KeptOption`] that got no answer in it asks tmux no more until the next pass, so a read pays
/// at most one call per option however many rows test it. [`list_fleet`], [`pane_dirs`],
/// [`one_row`], [`workdir_read`], [`label_of`], [`set_workdir`], [`pane_work`], the info screen's
/// gather, the panel's capture and the panel's open hold one. A guard begun while a pass is open
/// joins that pass, and only the guard that opened it ends it: one pass per outermost guard (#2518).
pub(crate) struct ReadPass {
    /// this guard opened the pass, as none was open at its begin, so its drop ends the pass
    owner: bool,
}

impl ReadPass {
    pub(crate) fn begin() -> ReadPass {
        let owner = PASS.get() == 0;
        if owner {
            let n = PASSES.get() + 1;
            PASSES.set(n);
            PASS.set(n);
        }
        ReadPass { owner }
    }
}

impl Drop for ReadPass {
    fn drop(&mut self) {
        if self.owner {
            PASS.set(0);
        }
    }
}

/// Declared in rank order: the derived `Ord` is the fleet sort.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    NeedsInput,
    Error,
    Running,
    Done,
    #[default]
    Unknown,
}

impl State {
    /// The `--json` spelling; `Unknown` is `""`, never a word.
    pub fn as_str(self) -> &'static str {
        match self {
            State::NeedsInput => "needs-input",
            State::Error => "error",
            State::Running => "running",
            State::Done => "done",
            State::Unknown => "",
        }
    }
}

impl std::str::FromStr for State {
    type Err = std::convert::Infallible;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "needs-input" => State::NeedsInput,
            "error" => State::Error,
            "running" => State::Running,
            "done" => State::Done,
            _ => State::Unknown,
        })
    }
}

impl From<&str> for State {
    fn from(s: &str) -> Self {
        let Ok(st) = s.parse();
        st
    }
}

impl PartialEq<&str> for State {
    fn eq(&self, o: &&str) -> bool {
        self.as_str() == *o
    }
}

#[derive(Default, Clone, PartialEq)]
pub struct Pane {
    pub id: String,
    pub wher: String,
    pub name: String,
    pub cmd: String,
    pub state: State,
    /// #1725: `state` is the transcript's, as the hooks set no `@panestate` (`read_transcript`).
    /// `accounts switch` does not read the pane's own session transcript, so [`Pane::busy`] takes
    /// such a state as no state from the hooks (#2671).
    pub state_from_transcript: bool,
    pub title: String,
    pub msg: String,
    pub sess: String,
    pub path: String,
    /// the dir the git facts came from, as `workdir::choose` picks it (#452, #1343)
    pub dir: String,
    pub root: String,
    pub queued: String,
    pub pid: String,
    pub review: String,
    pub doing: String,
    pub said: String,
    pub asked: String,
    pub loc: String,
    pub pm: String,
    /// seconds since the newest assistant row; not Duration, so the type can Hash
    pub since: Option<u64>,
    pub asked_since: Option<u64>,
    /// age of the newest transcript event of any kind
    pub idle_since: Option<u64>,
    /// `#{window_id}`, `@N`, as tmux gave it; the board checks it before use
    pub win: String,
    /// `@cockpit_subs` (#313): background subagents in flight at the agent's last Stop, the
    /// count of `type: "subagent"` in its `background_tasks`; 0 when unset, and 0 when set and
    /// not a count, which [`subagents::hook_count`] keeps for the footer and the switch (#2029)
    pub subs_n: u32,
    /// every subagent in the session's `subagents/` dir, oldest first (data::subagents)
    pub subs: Vec<subagents::Sub>,
    /// #2876: the session's `subagents/` dir while its files are unread: the board's fetch leaves
    /// them to its subagent thread, and [`Pane::subs`] stays empty until that thread's read lands.
    /// `None` once read, and for a pane with no such dir.
    pub subs_unread: Option<std::path::PathBuf>,
    /// #301: @panestate is set but no agent runs in the pane any more (a crash
    /// or a kill that let no hook run). The board draws it dimmed as ended.
    pub ended: bool,
    /// #460: `@cockpit_job_name`, the background job the poller bound this viewer
    /// pane to by its job marker; cleaned, since a job's name is untrusted. `""` when unbound.
    pub job: String,
    /// #2116: an agent's name, Field::AgentName, the plugin's `@cockpit_agent_name`: its session's
    /// name, else its folder's, the one [`workdir::choose`] picked at the agent's last move or
    /// session start, or before any, the last part of its current path. `""` for a pane that is no
    /// agent's, whose window names it, and where the plugin's formats are not loaded.
    pub agent_name: String,
    /// #454: the last tool_use (`doing`) came back with `is_error`: a denial or a
    /// failed command. A done row then shows `said` instead.
    pub doing_failed: bool,
    /// #1330 A2: the model of the newest main-thread model call: `opus` for a
    /// `claude-opus-…` id, else the raw id cleaned; never a guessed name
    pub model: String,
    /// #1330 A2: that call's context, input + cache_read + cache_creation tokens;
    /// `None` when no row in the window has usage
    pub ctx: Option<u64>,
    /// #1409: the pane's own name, `@cockpit_role` (Field::Role), cleaned; `""` when it has
    /// none. Shown before the title, never in its place: [`role_title`]
    pub role: String,
    /// #1600: the 5-hour and weekly allowance the status line shim read, `@panestate_rl`
    /// (Field::Allowance), as the fetch saw it; `None` when the pane has none, it is not the shim's
    /// shape, or no window of it is still open
    pub allow: Option<Allowance>,
    /// #1601: the name of the account (#1814, its config folder) whose dir the pane's claude uses,
    /// from the hooks' `@cockpit_cfg` (Field::Cfg); `?` when they could not record that dir:
    /// Claude Code's env scrub hid it, or it holds a control character (Field::CfgUnseen). `None`
    /// with one account or none, as there is no other to tell it from, none with that dir, or no
    /// hook state on the pane. Set by the fetch only
    pub account: Option<String>,
    /// #2671: `@cockpit_bg` (Field::Bg), the tasks that hold the pane's turn at its last Stop
    pub bg: Count,
    /// #2673: auto mode left the pane's claude on its closed account, as its draft gate left the
    /// restart, and the window has not ended at the fetch ([`spent_live`], Field::Spent)
    pub spent: bool,
    /// #1506: the open main-thread AskUserQuestion, read whole by the transcript fold (the rule
    /// [`transcript::open_ask`] names); `None` when none is open or the transcript is not read.
    /// The ask popup opens from it and closes when it goes or another takes its place
    pub ask: Option<crate::ask::model::Ask>,
}

/// #2671: `@cockpit_bg` as [`Pane::bg`] holds it: unset, a count of the tasks that hold the turn,
/// as the Stop hook writes it, or a value that is no such count, kept as read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Count {
    #[default]
    Unset,
    Held(u32),
    Bad(String),
}

/// #2673: whether Field::Spent's value `raw`, the spent mark of the pane's own claude ([`SPENT`]),
/// is one auto mode writes, `<end> <pid>:<start>`, and its window has not ended at `now`. Its
/// end is digits alone ([`agents::all_digits`]), and its claude a `pid:start` of digits
/// ([`agents::split_key`], as auto mode writes it): any other value shows nothing.
pub(crate) fn spent_live(raw: &str, now: u64) -> bool {
    let Some((end, claude)) = raw.split_once(' ') else {
        return false;
    };
    agents::all_digits(end) && end.parse::<u64>().is_ok_and(|e| now < e) && agents::split_key(claude).is_some()
}

/// #2671: `@cockpit_bg`'s value `raw` as a [`Count`]: empty is unset, a count above 0 is held,
/// anything else is kept as read. The hook unsets the option for 0 (`panestate::count`).
fn bg_of(raw: &str) -> Count {
    match raw.parse::<u32>() {
        _ if raw.is_empty() => Count::Unset,
        Ok(n) if n > 0 => Count::Held(n),
        _ => Count::Bad(raw.to_string()),
    }
}

/// #2671: who asks whether a pane's turn is over ([`Pane::busy`]): a person at a key, with `yes`
/// what they said yes to before a restart ([`Yes`]), or a path that runs with no person, which
/// takes only the hooks' done or error and has no yes to give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    Person { yes: Yes },
    Auto,
}

/// #2673: what a person said yes to before a restart, each apart, as the board asked it or
/// `accounts switch`'s `--yes` (all), `--yes=text` or `--yes=background` gives it: `text`, the
/// loss of unsent or queued text, and `background`, a background command claude would
/// lose track of (#2671). `dropped`, `resume restart`'s `--yes=dropped`, is what the resume
/// starts the claude without that changes its session: a flag, bypassPermissions, or a login or
/// provider variable (#2671). A yes covers only what it names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Yes {
    pub text: bool,
    pub background: bool,
    pub dropped: bool,
}

/// #2671: why [`Pane::busy`] holds a pane's claude busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Busy {
    /// the hooks say a turn runs
    Running,
    /// the hooks say the turn waits for an answer
    Asking,
    /// a background subagent runs ([`Pane::subs_running`])
    Subagents,
    /// the hooks set no state, or only the transcript gave one, and an automatic path asks
    NoState,
    /// the pane shows a background job, bound by the poller, not a claude of its own
    Job,
    /// tasks that hold the turn run, `@cockpit_bg`
    BgHeld,
    /// `@cockpit_bg` is no count, as read
    BgBad(String),
}

/// #2671: what [`Pane::busy`] finds of a pane's claude: between turns, between turns for all it can
/// tell but with a background command that may still run, which a person is asked about before a
/// restart, or busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Free,
    Ask(Doubt),
    Busy(Busy),
}

/// #2671: why [`Pane::busy`] cannot tell that no background command of a person's claude runs.
/// Neither state leaves a count of them in `@cockpit_bg`: Esc fires no Stop, nor does a claude
/// that has had no prompt yet, and the turn that ends in an error fires StopFailure, not Stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// the hooks set no state, or only the transcript gave one: before its first prompt, or after
    /// Esc cut a turn
    NoState,
    /// the hooks' `error`, the end of a turn that failed
    Error,
}

impl Doubt {
    /// #2671: what the switch's second read ([`unchanged`]) names for `self` in its refusal of a
    /// claude it first read as [`Verdict::Free`].
    pub(crate) fn now(self) -> &'static str {
        match self {
            Doubt::NoState => "no state from its hooks",
            Doubt::Error => "error",
        }
    }
}

impl Busy {
    /// #2671: what the switch's second read ([`unchanged`]) names for `self` in its refusal, with
    /// `state` the hooks' state it read: the state for a turn that runs or asks, else the reason.
    pub(crate) fn now(&self, state: State) -> String {
        match self {
            Busy::Running | Busy::Asking => state.as_str().to_string(),
            Busy::Subagents => "background subagents running".to_string(),
            Busy::NoState => "no state from its hooks".to_string(),
            Busy::Job => "a background job's session".to_string(),
            Busy::BgHeld => "background tasks that hold its turn".to_string(),
            Busy::BgBad(v) => format!("@cockpit_bg reads {v:?}"),
        }
    }
}

/// #1600: one window of a status line reading, at the fetch: the share used, in whole
/// percent rounded up, the seconds left until it resets, and whether the share left is at or
/// under the window's warning line (#1602).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub used: u8,
    pub left: u64,
    pub warn: bool,
}

/// The furthest a window's reset can be: a week and an hour. A reset further away, or one
/// already past, is not the window's now, so it shows nothing (#1600).
pub const RESET_MAX: u64 = 7 * 86400 + 3600;

/// The weekly window's length (#1602).
const WEEK: u64 = 7 * 86400;

/// #1602: per window, the share left, in whole percent, at or under which the window takes the
/// warning colour. `None`: that window has no line, as its option was refused or no read of it
/// has answered yet (#1709).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    pub five: Option<u8>,
    pub week: Option<u8>,
}

impl Lines {
    /// No line on either window: a reading read outside the board (#1603).
    pub const NONE: Lines = Lines { five: None, week: None };
}

/// #1600: the allowance Claude Code passed to the status line, at the fetch: how long ago
/// the shim read it, counted from the minute it stamped, each window still open, and whether
/// the weekly one runs ahead of its pace (#1602).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowance {
    pub age: u64,
    pub five: Option<Window>,
    pub week: Option<Window>,
    pub ahead: bool,
}

impl Allowance {
    /// `@panestate_rl` as scripts/agent-context writes it,
    /// `<minute>_<used 5h>_<reset 5h>_<used 7d>_<reset 7d>` in epoch seconds, read at `now`, each
    /// window held against its line in `lines` (#1602).
    /// `None` for a value of another shape ([`reading_fields`]). A window whose reset is past,
    /// or more than [`RESET_MAX`] away, is left out, and a value with no window left is `None`.
    pub fn parse(s: &str, now: u64, lines: Lines) -> Option<Self> {
        let (at, [w5, w7]) = reading_fields(s)?;
        // None: no such window, or none open now
        let window = |w: Option<(u8, u64)>, line: Option<u8>| {
            let (used, reset) = w?;
            let left = reset.saturating_sub(now);
            let warn = line.is_some_and(|l| 100 - used <= l);
            (1..=RESET_MAX).contains(&left).then_some(Window { used, left, warn })
        };
        let age = now.saturating_sub(at);
        let (five, week) = (window(w5, lines.five), window(w7, lines.week));
        let a = Allowance {
            age,
            five,
            week,
            ahead: week.is_some_and(|w| ahead(w, age)),
        };
        (a.five.is_some() || a.week.is_some()).then_some(a)
    }
}

/// #1603: a reading's fields: the minute it was read, then the 5-hour and the weekly window, each
/// its used share and its reset, or `None` ([`reading_fields`]).
pub(crate) type Fields = (u64, [Option<(u8, u64)>; 2]);

/// #1603: the fields of `@panestate_rl` as scripts/agent-context writes them, for
/// [`Allowance::parse`] and for an account's kept reading: the minute it was read, then each
/// window's used share and reset in epoch seconds, `None` for `-_-`, the one spelling of a window
/// the payload lacked. `None` for a value of another shape: another count of fields, a share over
/// 100, a number not plain digits.
pub(crate) fn reading_fields(s: &str) -> Option<Fields> {
    let num = |x: &str| if agents::all_digits(x) { x.parse::<u64>().ok() } else { None };
    let window = |u: &str, r: &str| -> Option<Option<(u8, u64)>> {
        if (u, r) == ("-", "-") {
            return Some(None);
        }
        Some(Some((u8::try_from(num(u)?).ok().filter(|&n| n <= 100)?, num(r)?)))
    };
    let f: Vec<&str> = s.split('_').collect();
    let [at, u5, r5, u7, r7] = f[..] else { return None };
    Some((num(at)?, [window(u5, r5)?, window(u7, r7)?]))
}

/// #1602, claude-swap's pace rule (`src/claude_swap/pace.py`): a weekly window runs ahead when
/// its used share is 15 points or more over the share of the week gone since its reset, and
/// never in the first 24 hours after that reset. The week gone is the reading's, `age` seconds
/// before the fetch, as pace.py measures at its snapshot.
fn ahead(w: Window, age: u64) -> bool {
    let gone = WEEK.saturating_sub(w.left.saturating_add(age));
    gone >= 86400 && u64::from(w.used) * WEEK >= 15 * WEEK + 100 * gone
}

/// #1602: a warning line's option as the board reads it: unset is `default`, anything else a
/// whole number from 0 to 100.
fn warn_line(v: &str, default: u8) -> Result<u8, String> {
    match v.trim() {
        "" => Ok(default),
        n => Some(n)
            .filter(|n| agents::all_digits(n))
            .and_then(|n| n.parse::<u8>().ok())
            .filter(|&l| l <= 100)
            .ok_or_else(|| format!("{n:?} is not a whole number from 0 to 100")),
    }
}

/// #1602: the line in `read`, tmux's text of the option `name`, as [`warn_line`] reads it. A value
/// it refuses is no line, and the log says why.
fn warn_line_of(name: &str, read: &str, default: u8) -> Option<u8> {
    warn_line(read, default).map_err(|e| log(&format!("{name} refused: {e}"))).ok()
}

thread_local! {
    /// #1602: the 5-hour window's line, 10 unset.
    static WARN_5H: KeptOption<Option<u8>> = const { KeptOption::new("@cockpit_warn_5h", |name, read| warn_line_of(name, read, 10)) };
    /// #1602: the weekly window's line, 3 unset.
    static WARN_7D: KeptOption<Option<u8>> = const { KeptOption::new("@cockpit_warn_7d", |name, read| warn_line_of(name, read, 3)) };
}

/// #1600: the pane's `@panestate_rl` (Field::Allowance) at the fetch, held against the warning
/// lines (#1602). Each line is read at the first reading, and once in each later read pass until
/// tmux answers (#1709, #2371). A pane with no reading reads no line. Only the fetch reads it, the
/// one caller that draws it.
fn allowance(v: &str) -> Option<Allowance> {
    if v.is_empty() {
        return None;
    }
    Allowance::parse(v, sessions::now(), warn_lines())
}

/// #1602: the warning lines, each read at the first call and, until tmux answers, at each later
/// call outside a read pass and once in each pass (#1709, #2371). Unread or refused, a window has
/// no line. The board's fetch and the accounts picker hold a reading against them.
pub(crate) fn warn_lines() -> Lines {
    let line = |l: Option<&Option<u8>>| l.copied().flatten();
    Lines {
        five: WARN_5H.with(|o| o.with_value(line)),
        week: WARN_7D.with(|o| o.with_value(line)),
    }
}

/// Skips the three ages and the whole allowance (#1600), whose countdown and age change every
/// tick: they would defeat the redraw gate. `board::gate_extra` takes the allowance as printed,
/// and whether each part warns (#1709). Destructured so a new field fails to compile until it is
/// placed.
impl Hash for Pane {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Pane {
            id,
            wher,
            name,
            cmd,
            state,
            title,
            msg,
            sess,
            path,
            dir,
            root,
            queued,
            pid,
            review,
            doing,
            said,
            asked,
            loc,
            pm,
            since: _,
            asked_since: _,
            idle_since: _,
            win,
            subs_n,
            subs,
            subs_unread,
            ended,
            job,
            agent_name,
            doing_failed,
            model,
            ctx,
            role,
            allow: _,
            account,
            state_from_transcript,
            bg,
            spent,
            ask,
        } = self;
        [
            id, wher, name, cmd, title, msg, sess, path, dir, root, queued, pid, review, doing, said, asked, loc, pm, win, job, agent_name,
            model, role,
        ]
        .hash(h);
        (state, subs_n, ended, doing_failed, ctx, account).hash(h);
        (state_from_transcript, bg, spent).hash(h);
        // an ask is drawn by its text, in `msg`; its id says when another took its place
        ask.as_ref().map(|a| a.use_id.as_str()).hash(h);
        // Sub hashes only what changes its drawing: never `started`, tokens by the thousand.
        subs.hash(h);
        // #2876: drawn as whether it is read, never by where
        subs_unread.is_some().hash(h);
    }
}

impl Pane {
    /// #1725, #2671: whether this pane's claude is between turns for `by`, the one rule of it. A
    /// running turn or one waiting for an answer holds it, and so does a background subagent
    /// ([`Pane::subs_running`], #1984): a Stop with subagents in flight is a pause, and a restart
    /// would end them. The hooks' `done` frees it, and so does their `error`, which a turn that hit
    /// a limit leaves, for `Auto`. With no state from the hooks, or one only the transcript filled
    /// in ([`Pane::state_from_transcript`], which `accounts switch` does not read), `Auto` holds
    /// it ([`Busy::NoState`]). A `Person` is asked instead ([`Verdict::Ask`]): such a claude
    /// may be one that has had no prompt yet, or one whose turn Esc cut, whose background commands
    /// may still run, and so may those of a turn that ended in an error. A person's claude is held
    /// by tasks `@cockpit_bg` counts, or by a value there that is no count, and, unless the hooks
    /// say done, by a background job the pane shows.
    pub fn busy(&self, by: Asker) -> Verdict {
        match self.state {
            State::Running => return Verdict::Busy(Busy::Running),
            State::NeedsInput => return Verdict::Busy(Busy::Asking),
            _ => {}
        }
        let doubt = match by {
            Asker::Auto if self.doubt() == Some(Doubt::NoState) => return Verdict::Busy(Busy::NoState),
            Asker::Auto => None,
            Asker::Person { .. } => self.doubt(),
        };
        if matches!(by, Asker::Person { .. }) {
            if doubt.is_some() && !self.job.is_empty() {
                return Verdict::Busy(Busy::Job);
            }
            match &self.bg {
                Count::Unset => {}
                Count::Held(_) => return Verdict::Busy(Busy::BgHeld),
                Count::Bad(v) => return Verdict::Busy(Busy::BgBad(v.clone())),
            }
        }
        if self.subs_running() > 0 {
            return Verdict::Busy(Busy::Subagents);
        }
        doubt.map_or(Verdict::Free, Verdict::Ask)
    }

    /// #2671: why a claude that runs no turn and waits for no answer may still run a background
    /// command, from its state alone: none for the hooks' `done`, [`Doubt::Error`] for their
    /// `error`, and [`Doubt::NoState`] for no state from the hooks or one only the transcript
    /// gave. The one place the doubt is decided; [`Pane::busy`] asks it.
    pub(crate) fn doubt(&self) -> Option<Doubt> {
        match self.state {
            State::Done if !self.state_from_transcript => None,
            State::Error if !self.state_from_transcript => Some(Doubt::Error),
            _ => Some(Doubt::NoState),
        }
    }

    /// #1984: how many of this pane's background subagents run: none once the pane has ended
    /// (#301), as a crash leaves its subagents `Running`; else those its subagent files say run,
    /// or, with no files to read (no transcript, no `subagents/` dir), the hook's count,
    /// [`Pane::subs_n`]. The one rule for the badge's running count ([`crate::board::sub_counts`])
    /// and for [`Pane::busy`].
    pub fn subs_running(&self) -> usize {
        if self.ended {
            0
        } else if self.subs.is_empty() {
            self.subs_n as usize
        } else {
            self.subs.iter().filter(|s| s.state == subagents::SubState::Running).count()
        }
    }

    pub fn label(&self) -> &str {
        // #2116: an agent's name, in the order the plugin's format gives it; a pane that is no
        // agent's has none, and its window names it
        [&self.agent_name, &self.name]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or("(no title)", |s| s.as_str())
    }

    /// How a message or a title names the pane (#1407): its `session:window`, its name
    /// (#1409) and its [`Pane::label`], cleaned for the terminal. The %id stays for the log.
    pub fn full_label(&self) -> Label {
        Label {
            wher: crate::pick::clean(&self.wher),
            role: self.role.clone(),
            title: crate::pick::clean(self.label()),
        }
    }
}

/// The most characters of a spelled [`Label`] a one-line list prints: `msg who`'s (#2683).
pub const LABEL_MAX: usize = 60;

/// A pane as a person reads it (#1407): its `session:window`, its name, `""` when it has
/// none (#1409), and its title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    pub wher: String,
    pub role: String,
    pub title: String,
}

impl Label {
    /// `session:window · role · title`, `dot` the theme's: the one place the `session:window`
    /// and the rest are joined. A pane with no name reads `session:window · title`.
    pub fn spelled(&self, dot: &str) -> String {
        format!("{} {dot} {}", self.wher, role_title(&self.role, &self.title, dot))
    }
}

/// `role · title`, or `title` alone for a pane with no name (#1409): the one place a pane's
/// name and its title are joined. The name goes first and never stands in for the title.
pub fn role_title(role: &str, title: &str, dot: &str) -> String {
    if role.is_empty() {
        title.to_string()
    } else {
        format!("{role} {dot} {title}")
    }
}

pub fn hash_rows(ps: &[Pane], extra: &str) -> u64 {
    let mut h = DefaultHasher::new();
    ps.hash(&mut h);
    extra.hash(&mut h);
    h.finish()
}

/// The last `cap` bytes as whole rows, decoded lossily: the window can open
/// mid-codepoint. Every line returned is a complete record. The board's own
/// transcript reads the delta instead (`fold::windowed`), which must equal this.
/// A seek or read error is no rows: [`read_tail`] gives it.
fn tail(f: &mut File, len: u64, cap: u64) -> Vec<String> {
    read_tail(f, len, cap).unwrap_or_default()
}

/// [`tail`] with its seek or read error, for a reader that says so: the doctor's (#1946).
fn read_tail(f: &mut File, len: u64, cap: u64) -> std::io::Result<Vec<String>> {
    let off = len.saturating_sub(cap);
    f.seek(SeekFrom::Start(off.saturating_sub(1)))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let mut on_boundary = true;
    if off > 0 && !buf.is_empty() {
        on_boundary = buf.remove(0) == b'\n';
    }
    let s = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = s.lines().map(String::from).collect();
    if !on_boundary && !lines.is_empty() {
        lines.remove(0);
    }
    Ok(lines)
}

/// The one place doing/said/asked are built, so the one place to clean them, by
/// [`crate::pick::clean`]: a TAB would split a `--rows` record, U+2028 or U+2029 would split
/// it for a reader that splits at every line break, and a bidi control in model-written text
/// would reorder the row (#453, #1887).
fn first_line(s: &str) -> String {
    let one = s.trim().lines().next().unwrap_or("");
    crate::pick::clean(one).trim().to_string()
}

/// What the tail says, held as timestamps rather than ages: the ages move every
/// second, these do not, so only these are worth caching.
#[derive(Clone, Debug, Default, PartialEq)]
struct Facts {
    tool: String,
    text: String,
    user: String,
    /// the newest assistant row; `newest` is the newest row of any type
    at: Option<SystemTime>,
    user_at: Option<SystemTime>,
    newest: Option<SystemTime>,
    /// `Unknown` when the tail said nothing
    state: State,
    /// the newest main-thread row's `cwd`, else the one the last read kept (#452)
    cwd: String,
    /// the newest open AskUserQuestion read whole (#1506), `None` when none is open
    ask: Option<crate::ask::model::Ask>,
    /// #454: the newest tool_use's result came back with `is_error`
    tool_failed: bool,
    /// #1330 A3: the newest turn row is the interrupt marker, nothing after it
    interrupted: bool,
    /// #1330 A2: the newest main-thread model call's model and context
    model: String,
    ctx: Option<u64>,
    /// #462: each folder the main thread's tool calls worked in and the newest call's time
    active: Vec<(String, SystemTime)>,
}

/// A read's (len, mtime), the file's (device, inode), and what it said.
type Tail = (u64, SystemTime, (u64, u64), Facts);

thread_local! {
    /// Keyed on (len, mtime). The path is re-resolved every tick because
    /// `/compact` and `--resume` rotate the file. The (device, inode) says
    /// whether a kept cwd is this file's (#452).
    static TAILS: std::cell::RefCell<HashMap<String, Tail>> =
        std::cell::RefCell::new(HashMap::new());
}

/// One row can be hundreds of KB, which a small window would read past.
const TAIL_FIRST: u64 = 256 * 1024;
const TAIL_MAX: u64 = 2 * 1024 * 1024;

/// The newest human prompt a transcript has shown (#337). A turn that writes more
/// than `TAIL_FIRST` pushes its own prompt out of the window, and `asked_since` is
/// the anchor "since the last prompt" is measured from, so it is kept here.
#[derive(Clone)]
struct Prompt {
    /// (device, inode): another file at the same path is another transcript
    file: (u64, u64),
    /// the length at the last read; a file below it was rewritten
    len: u64,
    user: String,
    user_at: Option<SystemTime>,
}

thread_local! {
    /// One per transcript path, held for the life of the thread. The board's
    /// worker thread polls for as long as it runs; a one-shot `--json` or `--rows`
    /// reads each file once and starts with nothing.
    static PROMPTS: std::cell::RefCell<HashMap<String, Prompt>> =
        std::cell::RefCell::new(HashMap::new());
}

fn read_facts(path: &str) -> Facts {
    let Ok(mut f) = File::open(path) else { return Facts::default() };
    let Ok(md) = f.metadata() else { return Facts::default() };
    let (len, mtime) = (md.len(), md.modified().unwrap_or(SystemTime::UNIX_EPOCH));
    let hit = TAILS.with(|c| {
        c.borrow()
            .get(path)
            .filter(|(l, m, _, _)| *l == len && *m == mtime)
            .map(|(_, _, _, v)| v.clone())
    });
    if let Some(fa) = hit {
        return fa;
    }
    let file = (md.dev(), md.ino());
    // #452: the cwd the last read saw, unless another file stands at the path now
    // (another inode, or this one rewritten shorter)
    let seen_cwd = TAILS.with(|c| {
        let c = c.borrow();
        let e = c.get(path).filter(|(l, _, id, _)| *id == file && *l <= len);
        e.map(|(_, _, _, f)| f.cwd.clone())
    });
    // A gap past what the window can scan may hold a newer prompt: nothing is kept then.
    let kept = PROMPTS.with(|c| {
        let c = c.borrow();
        c.get(path)
            .filter(|p| p.file == file && p.len <= len && len - p.len <= TAIL_MAX)
            .cloned()
    });
    // The window reaches back to the last read, so a prompt written and buried
    // between two reads is seen, not the older one that was kept.
    let first = kept.as_ref().map_or(TAIL_FIRST, |p| (len - p.len).clamp(TAIL_FIRST, TAIL_MAX));
    // Known gap: over 256 KB written after an open ask still finds a row, so
    // the window never grows to reach the ask.
    let mut fa = fold::windowed(path, &mut f, &md, first, TAIL_MAX);
    // A quiet stretch of rows with no cwd must not push it out of the window.
    if fa.cwd.is_empty() {
        fa.cwd = seen_cwd.unwrap_or_default();
    }
    if fa.user.is_empty()
        && fa.user_at.is_none()
        && let Some(p) = kept
    {
        (fa.user, fa.user_at) = (p.user, p.user_at);
    }
    PROMPTS.with(|c| {
        let mut c = c.borrow_mut();
        if fa.user.is_empty() && fa.user_at.is_none() {
            c.remove(path);
        } else {
            c.insert(
                path.to_string(),
                Prompt {
                    file,
                    len,
                    user: fa.user.clone(),
                    user_at: fa.user_at,
                },
            );
        }
    });
    TAILS.with(|c| c.borrow_mut().insert(path.to_string(), (len, mtime, file, fa.clone())));
    fa
}

/// The facts of whole rows, oldest first.
#[cfg(test)]
fn parse(lines: Vec<String>) -> Facts {
    let mut f = fold::Fold::default();
    lines.iter().for_each(|l| f.step(0, l));
    f.view(0)
}

/// doing / said / asked and their ages, from the tail of the session transcript,
/// which `transcript::locate` finds under `roots` from `opt` (@cockpit_transcript), the session id
/// and the cwd. Returns the transcript's cwd, `""` when it has none, and the git trees
/// its tool calls reached with their ages (#462).
fn read_transcript(p: &mut Pane, opt: &str, roots: &[std::path::PathBuf]) -> (String, Vec<workdir::Recent>) {
    let Some(t) = transcript::locate(roots, opt, &p.sess, &p.path) else {
        return Default::default();
    };
    let fa = read_facts(&t.to_string_lossy());
    let found = transcript_candidates(&fa);
    // @panestate wins, with one exception below; the transcript speaks for panes the hooks
    // never touched. A pane bound to a job is the poller's: no @panestate is its idle, never
    // unknown, and the transcript never overrides its state (#448).
    if p.state == State::Unknown && p.job.is_empty() {
        p.state = fa.state;
        p.state_from_transcript = true;
    }
    esc_cut(p, || fa.interrupted);
    // #453: the hook's text is generic; an open question says what is owed
    if p.state == State::NeedsInput
        && let Some(q) = fa.ask.as_ref().and_then(transcript::question)
    {
        p.msg = q;
    }
    p.ask = fa.ask;
    p.doing = fa.tool;
    p.doing_failed = fa.tool_failed;
    p.model = fa.model;
    p.ctx = fa.ctx;
    p.said = fa.text;
    p.asked = fa.user;
    p.since = fa.at.and_then(age);
    p.asked_since = fa.user_at.and_then(age);
    p.idle_since = fa.newest.and_then(age);
    found
}

/// #1330 A3: Esc fires no hook (#1332), so the hooks' running outlives an interrupted turn. When
/// `interrupted` says the interrupt is the newest turn row, `p` shows idle, as an unset state
/// does; nothing is written to tmux. A newer prompt, assistant row, tool_result or harness row that
/// starts a turn (a `<task-notification>`, #1333) clears it, and needs-input, error and done stay
/// the hooks'. Known gap: between Enter and Claude Code writing the prompt row, a fresh running
/// still reads idle. The one rule of it, for the board's fetch ([`read_transcript`]) and the
/// switch's reads ([`agent_at`], #2671); `interrupted` is asked only for a running pane with no
/// job.
fn esc_cut(p: &mut Pane, interrupted: impl FnOnce() -> bool) {
    if p.state == State::Running && p.job.is_empty() && interrupted() {
        p.state = State::Unknown;
    }
}

/// The transcript's candidates for the work dir (#452, #462): its cwd and the git trees its tool
/// calls reached, with their ages. [`read_transcript`] and [`folder_name`] take them so.
fn transcript_candidates(fa: &Facts) -> (String, Vec<workdir::Recent>) {
    (fa.cwd.clone(), activein::recent(&fa.active, SystemTime::now()))
}

/// #2116: the name of the folder [`workdir::choose`] picks for a pane whose session hook has just
/// written `dir` as its @cockpit_dir and @cockpit_cwd, with the session's transcript at
/// `transcript`: the session verb publishes it as @cockpit_folder. Those two options name no
/// declared folder, so a tree the agent's commands reached in the last [`workdir::ACTIVE_MAX_AGE`]
/// seconds ranks first, then `dir`. The hook checked that `dir` is a folder, so the pane's cwd,
/// the last rank, answers only when it went since: then the name is empty, and the tab shows the
/// last part of pane_current_path, as that rank would.
pub(crate) fn folder_name(dir: &str, transcript: Option<&str>) -> String {
    let (transcript_cwd, active) = transcript.map(|t| transcript_candidates(&read_facts(t))).unwrap_or_default();
    let w = workdir::choose(&Candidates {
        transcript_cwd,
        active,
        ..Candidates::from_options(dir, dir)
    });
    folder_of(&w.dir)
}

/// A work folder's name as @cockpit_folder holds it (#2116): the last part of `dir`, cleaned, or
/// `dir` itself where it has none, as `/`. [`folder_name`] and [`set_workdir`] publish it so.
fn folder_of(dir: &str) -> String {
    name_of(std::path::Path::new(dir).file_name().and_then(|n| n.to_str()).unwrap_or(dir))
}

fn age(t: SystemTime) -> Option<u64> {
    SystemTime::now().duration_since(t).ok().map(|d| d.as_secs())
}

/// "2026-08-26T18:27:47.123Z" to SystemTime. Days-from-civil (Howard Hinnant),
/// so the crate needs no chrono for one timestamp format.
fn rfc3339(t: &str) -> Option<SystemTime> {
    let (date, time) = t.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, dd) = (d.next()??, d.next()??, d.next()??);
    let mut tt = time.trim_end_matches('Z').split(':');
    let (h, mi) = (tt.next()?.parse::<i64>().ok()?, tt.next()?.parse::<i64>().ok()?);
    let s = tt.next()?.parse::<f64>().ok()?;
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + dd - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + h * 3600 + mi * 60 + s as i64;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs.max(0) as u64))
}

/// One `ps` for the whole fleet, serving both the agent classifier and the
/// session lookup.
#[derive(Default)]
struct Procs {
    kids: HashMap<String, Vec<String>>,
    /// pid to the lowercased basename of its command
    comm: HashMap<String, String>,
}

/// `-axww`: every process, with no limit on the line's width. `comm` may
/// hold spaces, so only the two leading numeric fields are split.
fn procs() -> Procs {
    let out = Command::new("ps")
        .args(["-axww", "-o", "pid=,ppid=,comm="])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut t = Procs::default();
    for l in out.lines() {
        let mut it = l.split_whitespace();
        let (Some(pid), Some(ppid)) = (it.next(), it.next()) else {
            continue;
        };
        if pid.parse::<u64>().is_err() || ppid.parse::<u64>().is_err() {
            continue;
        }
        let comm: String = it.collect::<Vec<_>>().join(" ");
        t.comm.insert(pid.into(), comm_norm(&comm));
        t.kids.entry(ppid.into()).or_default().push(pid.into());
    }
    t
}

/// Capped, with a seen set: `ps` can report a process as its own parent.
const MAX_DEPTH: usize = 8;

fn tree(pid: &str, t: &Procs) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    let mut q = vec![(pid.to_string(), 0usize)];
    while let Some((p, d)) = q.pop() {
        // the lookup's child and all under it are the board's, not the pane's agent
        if !seen.insert(p.clone()) || agents::is_lookup_child(&p) {
            continue;
        }
        if d < MAX_DEPTH
            && let Some(k) = t.kids.get(&p)
        {
            q.extend(k.iter().map(|c| (c.clone(), d + 1)));
        }
        out.push(p);
    }
    out
}

/// `ps comm=` and a `/proc/<pid>/comm` read both give the kernel's 15-char
/// name, so one normalisation serves both: basename, no login dash, lowercase.
fn comm_norm(comm: &str) -> String {
    let comm = comm.split_whitespace().collect::<Vec<_>>().join(" ");
    let base = comm.rsplit('/').next().unwrap_or(&comm);
    base.trim_start_matches('-').to_ascii_lowercase()
}

/// #492: the pids under `pid` (itself first off the stack, as [`tree`] orders
/// them) from `<root>/<pid>/task/<tid>/children`, reading only that subtree,
/// where `ps -axww` lists every process on the box. `None` when `root` is not a
/// proc with `children` (a kernel without CONFIG_PROC_CHILDREN, or no proc at all) or a
/// process vanished mid-walk: the caller then asks `ps`, which is always right.
fn proc_tree(root: &std::path::Path, pid: &str) -> Option<Vec<String>> {
    if !root.join("self/task").is_dir() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    let mut q = vec![(pid.to_string(), 0usize)];
    while let Some((p, d)) = q.pop() {
        // the lookup's child and all under it are the board's, not the pane's agent
        if !seen.insert(p.clone()) || agents::is_lookup_child(&p) {
            continue;
        }
        if d < MAX_DEPTH {
            let mut kids = proc_children(root, &p)?;
            // ps lists siblings by pid, the kernel by creation: find_session takes the first hit
            kids.sort_by_key(|k| k.parse::<u64>().unwrap_or(0));
            q.extend(kids.into_iter().map(|c| (c, d + 1)));
        }
        out.push(p);
    }
    Some(out)
}

/// #2838: the children of process `pid` under `root`, from each of its threads' `children` files,
/// unsorted. `None` when its task folder or a children file cannot be read, as for a process that
/// ended during the read. The one read of a process's children, which [`proc_tree`] and
/// [`bg_under`] take.
fn proc_children(root: &std::path::Path, pid: &str) -> Option<Vec<String>> {
    let mut kids = vec![];
    for t in std::fs::read_dir(root.join(pid).join("task")).ok()? {
        let s = std::fs::read_to_string(t.ok()?.path().join("children")).ok()?;
        kids.extend(s.split_whitespace().map(str::to_string));
    }
    Some(kids)
}

/// `pid` and everything under it with each name, in [`tree`] order: from
/// `procs_t` when `ps` already ran this refresh, else a [`proc_tree`] walk,
/// else one `ps` kept in `procs_t` for the next ask. `COCKPIT_PROC_DIR` moves
/// the proc root, so a test can aim the walk at a fake one or at none.
fn lineage(pid: &str, procs_t: &mut Option<Procs>) -> Vec<(String, String)> {
    let root = std::env::var_os("COCKPIT_PROC_DIR").map_or_else(|| "/proc".into(), std::path::PathBuf::from);
    if procs_t.is_none()
        && let Some(ps) = proc_tree(&root, pid)
    {
        return ps
            .into_iter()
            .map(|p| {
                let c = std::fs::read_to_string(root.join(&p).join("comm")).unwrap_or_default();
                (p, comm_norm(&c))
            })
            .collect();
    }
    let t = procs_t.get_or_insert_with(procs);
    tree(pid, t)
        .into_iter()
        .map(|p| (p.clone(), t.comm.get(&p).cloned().unwrap_or_default()))
        .collect()
}

/// A live Claude renames itself to its version, so `2.1.246` and `2_1_246` are
/// agent names too.
pub(crate) fn agentish(comm: &str) -> bool {
    let b = cmd_base(comm);
    is_agent_cmd(&b) || version_shaped(&b)
}

/// A command name as the agent tests read it: the last path part, without its
/// leading dashes, in lowercase. The one copy in
/// Rust: agentish and basket's claude_cmd call it (#799).
pub(crate) fn cmd_base(comm: &str) -> String {
    comm.rsplit('/').next().unwrap_or(comm).trim_start_matches('-').to_ascii_lowercase()
}

/// Claude Code's version-shaped process title (`2.1.318`, `2_1_318`): a leading
/// digit, then only digits, dots and underscores, two or more of them dots or
/// underscores. The one copy of the rule in Rust: basket's claude_cmd calls it
/// (#776).
pub(crate) fn version_shaped(s: &str) -> bool {
    let seps = s.chars().filter(|c| *c == '.' || *c == '_').count();
    seps >= 2 && s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_')
}

/// A pane option or format `name`, a string literal (such as `"@cockpit_cfg"`), as a list-panes
/// field whose newline, tab and `\x1f` print as spaces, in one class, so a value cannot split a
/// row or a field. A macro, so [`FIELDS`], a `concat!` const, holds it too. FIELDS, the sessions
/// popup's message, the poller's scan (`poll::tick`) and `cockpit-tui panes` read their options
/// through it (#2718).
macro_rules! clean_option {
    ($name:literal) => {
        concat!("#{s/[\n\t\u{1f}]/ /:#{", $name, "}}")
    };
}
pub(crate) use clean_option;

/// #2673: whether the pane's spent mark ([`SPENT`]) names the claude in `@cockpit_claude_pid`, as
/// a tmux format, as a pid from an option is not trusted alone. A macro, so [`FIELDS`], a
/// `concat!` const, holds it too, and [`SPENT_MINE`] is the same text.
macro_rules! spent_mine {
    () => {
        "#{&&:#{@cockpit_claude_pid},#{m:* #{@cockpit_claude_pid},#{@cockpit_spent}}}"
    };
}

/// The list-panes field [`runs_agent`] reads as `glob`: 1 when the pane's command's basename is
/// in `@cockpit_agents_glob`.
pub const GLOB_FIELD: &str = "#{?#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},1,0}";

/// Whether a pane runs an agent now, from its [`GLOB_FIELD`] as read and its command: the glob
/// names it, or the command is version-shaped, as a live claude renames itself. The poller's
/// scan and the gone test (`panestate::gone`, #2711) ask it, and [`no_agent`] is its twin
/// inside the server.
pub fn runs_agent(glob: &str, cmd: &str) -> bool {
    glob == "1" || version_shaped(&cmd_base(cmd))
}

/// [`runs_agent`]'s test as a tmux format on the pane, which reads 1 whole only when the pane
/// runs no agent: [`GLOB_FIELD`] reads 0, and the command's basename does not match the regex,
/// which is [`version_shaped`]'s rule on [`cmd_base`]: any leading dashes, a digit, then only
/// digits, dots and underscores, two or more of them dots or underscores (case cannot matter to
/// digits). The two copies of that rule live side by side here (#2711).
pub fn no_agent() -> String {
    format!("#{{&&:#{{==:{GLOB_FIELD},0}},#{{==:#{{m/r:^-*[0-9]+[._][0-9]*[._][0-9._]*$,#{{b:pane_current_command}}}},0}}}}")
}

fn find_session(pid: &str, procs_t: &mut Option<Procs>) -> String {
    agents::resolve(&lineage(pid, procs_t))
}

/// repo⑂branch, the `±` string and the repo root, for one path.
pub fn git_facts(path: &str) -> (String, String, String) {
    fleet::scan(&[path.to_string()]).facts.remove(path).unwrap_or_default()
}

/// How long a refetched dir's facts live at least: what a repo whose scan is
/// quick waits between two scans.
const GIT_TTL: Duration = Duration::from_secs(10);

/// A dir is scanned again this many times as long as its last scan took, when
/// that is past [`GIT_TTL`]: a scan of 4.5 s (three full-tree git steps of
/// about 1.5 s on a Windows drive under WSL) waits 18 s, so git is busy a fifth
/// of the time for it rather than a third. Under 2.5 s nothing changes.
const GIT_SCAN_K: u32 = 4;

/// The longest a refetched dir's facts live: its counts are then at most this,
/// plus a tick, plus the next scan's own time, plus one more tick old (a scan
/// still running at a read lands for the next), about 31 s for a scan of 9 s.
const GIT_TTL_MAX: Duration = Duration::from_secs(20);

/// #492: a pane changing state refetches its dir, but not twice inside this
/// gap. The flip waits for the gap to pass, so a burst of flips costs one fetch.
const GIT_FLIP_GAP: Duration = Duration::from_secs(3);

/// #2363: how long a one-shot read ([`list_panes`]: `--json`, `--rows`, `info`)
/// waits for the git scans it starts. Its output is final, with no next read to
/// fill in counts. A normal scan takes well under a second (gitsafe's `STALE`).
/// The board's reads do not wait, so its "tmux is not answering" card, at `HUNG`
/// (board.rs), counts no git time. A dir with no counts yet reads blank there
/// while its scan is under this old, and `git slow` past it ([`no_counts`]).
const GIT_WAIT: Duration = Duration::from_secs(1);

/// What [`fill_git_at`] runs for each dir that needs facts: where rev-parse
/// places it ([`fleet::probe`]) and a repo's diff scan ([`fleet::stat_of`]), or
/// a test's fakes. Shared with the thread the scans run on.
#[derive(Clone)]
struct GitScan {
    locate: Arc<dyn Fn(&str) -> fleet::Located + Send + Sync>,
    /// the root and the git dir
    count: Arc<CountFn>,
}

/// [`GitScan`]'s `count`: a repo's diff scan, given its root and git dir.
type CountFn = dyn Fn(&str, &str) -> String + Send + Sync;

impl GitScan {
    fn real() -> Self {
        GitScan {
            locate: Arc::new(fleet::probe),
            count: Arc::new(fleet::stat_of),
        }
    }
}

/// [`GitCache`]'s `landed`: what each dir's scan handed on, and the condvar that wakes a read.
type Landed = Arc<(Mutex<HashMap<String, fleet::Landing>>, Condvar)>;

struct GitEntry {
    at: Instant,
    /// when the entry expires: [`git_life`] of its scan's time after a
    /// refetch, a spread of 2 s to [`GIT_TTL`] for a dir seen the first time
    /// (see [`first_life`])
    due: Instant,
    /// a pane here changed state since `at`
    flip: bool,
    /// its counts have landed; false while it holds only rev-parse's loc, whose
    /// row reads [`no_counts`] for its counts, and its `due` is not read, as its
    /// dir is in flight
    counted: bool,
    facts: fleet::Facts,
}

#[derive(Default)]
struct GitCache {
    /// by path
    facts: HashMap<String, GitEntry>,
    /// each pane's state at the last fetch, by pane id
    seen: HashMap<String, State>,
    /// dirs met for the first time so far, the jitter's salt
    firsts: u64,
    /// dirs whose scan has started and not been taken from `landed` yet, with
    /// when the read started it, on the real clock, as the wait's `until` is
    flight: HashMap<String, Instant>,
    /// what the scan threads found, by path, until a read takes it: a dir's loc,
    /// then its whole facts and how long its scan took, which replace the loc
    /// if no read took it yet; the condvar wakes a read waiting on them
    landed: Landed,
}

thread_local! {
    /// Five git forks per repo are worth paying every 10 s, not every tick, and
    /// less often for a repo whose scan is slow ([`git_life`]);
    /// a pane changing state is when its diff most likely moved, so it refetches.
    static GIT: std::cell::RefCell<GitCache> = std::cell::RefCell::default();
}

/// #492: how long a dir met for the first time lives: 2, 4, 6, 8 or 10 s,
/// fixed by its path and arrival order. Fifty dirs met in one tick would
/// otherwise expire in one tick, every 10 s, and fork 300 git processes at once;
/// in five slots a refresh is about a fifth of them, still big enough to run
/// in parallel, and the period stays 10 s so forks per window do not grow.
fn first_life(path: &str, n: u64) -> Duration {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    (path, n).hash(&mut h);
    GIT_TTL / 5 * (1 + (h.finish() % 5) as u32)
}

/// How long the facts of a dir live after a refetch whose scan took `took`:
/// [`GIT_SCAN_K`] times that, at least [`GIT_TTL`] and at most [`GIT_TTL_MAX`].
fn git_life(took: Duration) -> Duration {
    (took * GIT_SCAN_K).clamp(GIT_TTL, GIT_TTL_MAX)
}

/// `dirs` is each pane's work dir candidates, in `ps` order. `wait` is how long
/// the read waits for the scans it starts: [`GIT_WAIT`] or none.
fn fill_git(ps: &mut [Pane], dirs: &[Candidates], wait: Duration) {
    // the tree each pane works in (#253, #452, #1343)
    let dirs: Vec<String> = dirs.iter().map(|c| workdir::choose(c).dir).collect();
    GIT.with(|c| fill_git_at(&mut c.borrow_mut(), ps, &dirs, Instant::now(), wait, &GitScan::real()));
}

/// [`fill_git`] at time `now`, asking `scan` for the dirs that need facts. An
/// entry is refetched when it is past its `due`, [`git_life`] of its last
/// scan's time, or when a pane in it changed state and the entry is at least
/// [`GIT_FLIP_GAP`] old, however slow its scan. The new life starts at the read
/// that takes the landing, its `now`, not when the scan lands. Nothing else
/// is refetched, so no entry is older than [`GIT_TTL_MAX`] plus two ticks plus
/// the time its refresh scan takes: an entry stays until that scan lands, at
/// the next read when it is still running at one. Each git that scan runs stops
/// by its own limit, counted from that git's start: gitsafe's `PROBE_WAIT` for
/// the rev-parse and `SCAN_WAIT` for the count (#2367). A git past it is killed,
/// and the dir lands [`fleet::GIT_TIMED_OUT`] in place of its old facts. The
/// limits do not bound when the entry lands: in [`fleet::locate_then_count`] a
/// count first waits for a free worker, behind every rev-parse and the counts
/// queued before it.
///
/// #2363: one slow repo holds up no read. The scans run on threads of their
/// own ([`fleet::locate_then_count`]): rev-parse for every dir first, then one
/// diff scan per dir. The read waits for the scans it started up to `wait`:
/// [`GIT_WAIT`] for a one-shot read, none for the board's. A dir whose scan is
/// still running then keeps the facts it had. One with no counts yet reads
/// [`no_counts`], with its repo and branch once rev-parse answered and with no
/// loc while it has not. The read never kills that scan: its facts land at a
/// later read, and no second scan of the dir starts while it runs.
fn fill_git_at(c: &mut GitCache, ps: &mut [Pane], dirs: &[String], now: Instant, wait: Duration, scan: &GitScan) {
    for (p, d) in ps.iter().zip(dirs) {
        if c.seen.get(&p.id) != Some(&p.state)
            && let Some(e) = c.facts.get_mut(d)
        {
            e.flip = true;
        }
    }
    c.seen = ps.iter().map(|p| (p.id.clone(), p.state)).collect();
    let mut missing: Vec<String> = dirs
        .iter()
        .filter(|d| {
            !c.flight.contains_key(*d)
                && c.facts
                    .get(*d)
                    .is_none_or(|e| now >= e.due || (e.flip && now.duration_since(e.at) >= GIT_FLIP_GAP))
        })
        .cloned()
        .collect();
    missing.sort();
    missing.dedup();
    let start = Instant::now();
    c.flight.extend(missing.iter().map(|d| (d.clone(), start)));
    if !missing.is_empty() {
        let (todo, scan, landed) = (missing.clone(), scan.clone(), Arc::clone(&c.landed));
        // one diff scan per dir, so a slow one holds up no other; at most
        // PARALLEL per read, and one per dir across reads
        std::thread::spawn(move || {
            fleet::locate_then_count(&todo, &*scan.locate, &*scan.count, |d, got| {
                landed.0.lock().unwrap().insert(d.to_string(), got);
                landed.1.notify_all();
            });
        });
    }
    let until = start + wait;
    let landed = Arc::clone(&c.landed);
    let found = {
        let (lock, cv) = &*landed;
        let mut got = lock.lock().unwrap();
        while missing.iter().any(|d| !matches!(got.get(d), Some(fleet::Landing::Done(..)))) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            got = cv.wait_timeout(got, left).unwrap().0;
        }
        let mut found: Vec<(String, fleet::Landing)> = std::mem::take(&mut *got).into_iter().collect();
        // in path order, as the jitter's salt counts arrivals
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    };
    for (d, got) in found {
        let (facts, took) = match got {
            fleet::Landing::Done(facts, took) => (facts, took),
            // only its loc so far: the dir stays in flight, and one with counts
            // keeps them while this refresh runs
            fleet::Landing::Loc(facts) => {
                if c.facts.get(&d).is_none_or(|e| !e.counted) {
                    let e = GitEntry {
                        at: now,
                        due: now,
                        flip: false,
                        counted: false,
                        facts,
                    };
                    c.facts.insert(d, e);
                }
                continue;
            }
        };
        c.flight.remove(&d);
        // the life starts now, at this read, not when the scan landed (see above)
        let life = if c.facts.get(&d).is_some_and(|e| e.counted) {
            git_life(took)
        } else {
            c.firsts += 1;
            first_life(&d, c.firsts)
        };
        c.facts.insert(
            d,
            GitEntry {
                at: now,
                due: now + life,
                flip: false,
                counted: true,
                facts,
            },
        );
    }
    let used: HashSet<&String> = dirs.iter().collect();
    c.facts.retain(|d, _| used.contains(d));
    for (p, d) in ps.iter_mut().zip(dirs) {
        (p.loc, p.pm, p.root) = match c.facts.get(d) {
            Some(e) if e.counted => e.facts.clone(),
            got => {
                // no counts yet: its loc and root once rev-parse answered
                let (loc, _, root) = got.map(|e| e.facts.clone()).unwrap_or_default();
                (loc, no_counts(c, d).into(), root)
            }
        };
        p.dir = d.clone();
    }
}

/// What the row of a dir with no counts yet reads for them: [`fleet::GIT_PENDING`],
/// a blank stat, while its scan is under [`GIT_WAIT`] old, then [`fleet::GIT_SLOW`].
/// The age is on the real clock, as the wait's is, so a read that waited
/// [`GIT_WAIT`] for a scan never shows it blank.
fn no_counts(c: &GitCache, d: &str) -> &'static str {
    match c.flight.get(d) {
        Some(t) if t.elapsed() < GIT_WAIT => fleet::GIT_PENDING,
        _ => fleet::GIT_SLOW,
    }
}

/// A pane's name, set on purpose by `scripts/tmux-rename pane` and only with `-p` (#1408).
const ROLE: &str = "@cockpit_role";

/// #1408: the panes whose own `@cockpit_role` is `name`, in tmux's order. Each pane's value is
/// read with `show-options -p`, all in one tmux call: a format reads the window's value for a
/// pane with none, and a server's ahead of the pane's own. Each answer is one line, the pane's
/// [`option_record`]. A pane gone since the list prints nothing. `None` when tmux is not
/// reachable.
pub fn panes_named(name: &str) -> Option<Vec<String>> {
    let ids = tmux(&["list-panes", "-a", "-F", "#{pane_id}"])?;
    let mut argv: Vec<String> = vec![];
    for id in ids.split('\n').filter(|id| !id.is_empty()) {
        if !argv.is_empty() {
            argv.push(";".into());
        }
        let rec = option_record(id);
        argv.extend(["show-options", "-pq", "-t", id, "-F", rec.as_str(), ROLE].map(String::from));
    }
    // no pane, no call: tmux with no command at all is new-session
    if argv.is_empty() {
        return Some(vec![]);
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let out = tmux(&argv)?;
    // split, not lines: lines would take a value's trailing \r off with the newline
    let named = out.split('\n').filter_map(|l| l.split_once('\u{1f}')).filter(|(_, v)| *v == name);
    Some(named.map(|(id, _)| id.to_string()).collect())
}

thread_local! {
    /// `|claude|codex|…|` from cockpit.tmux, so the user's list is the only copy. Empty (plugin
    /// not loaded) leaves @panestate as the only test.
    static AGENT_GLOB: KeptOption<String> = const { KeptOption::new("@cockpit_agents_glob", |_, read| read.trim().to_string()) };
}

/// The agent list, handed to `look`; `None` while no read of it has answered. A read that failed
/// is no empty list: a board started while tmux did not answer would name no agent by its
/// command for its whole run.
fn with_agent_glob<T>(look: impl FnOnce(Option<&str>) -> T) -> T {
    AGENT_GLOB.with(|g| g.with_value(|g| look(g.map(String::as_str))))
}

/// Whether the agent list names any command; `None` while its read has not answered.
fn agents_listed() -> Option<bool> {
    with_agent_glob(|g| g.map(|g| !g.is_empty()))
}

/// The agent list read, for a caller that must refuse without it: while the list is unread,
/// [`agentish`] names no command an agent's. The layout save's, `cockpit-tui resume`'s,
/// [`agents_on`]'s, and [`row_work`]'s, for [`pane_work`] and the info screen (#2467).
pub(crate) fn agents_read() -> Result<(), &'static str> {
    agents_listed().map(drop).ok_or(AGENTS_UNREAD)
}

/// [`agents_read`]'s refusal, which `msg who` names for an empty label too (#2683).
pub const AGENTS_UNREAD: &str = "tmux did not answer the read of the agent list, @cockpit_agents_glob";

/// #2056: the agent list names a command, for a caller that must refuse while it names none, as
/// on a server cockpit.tmux has not loaded. [`agentish`] then names only a version-shaped command
/// an agent's, so a claude whose hooks set no @panestate, and whose pane shows no version-shaped
/// name, is not seen. An unread list is [`agents_read`]'s to refuse, which its caller asks first.
/// [`agents_on`]'s, the layout save's ([`layout_panes`]) and `cockpit-tui resume`'s (#2066). The
/// refusal names the fix, the plugin's load: cockpit.tmux sets the list whenever it is empty.
pub(crate) fn agents_named() -> Result<(), &'static str> {
    match agents_listed() {
        Some(false) => Err("the agent list, @cockpit_agents_glob, is empty: cockpit.tmux sets it, so load the plugin in the tmux config"),
        _ => Ok(()),
    }
}

fn is_agent_cmd(cmd: &str) -> bool {
    with_agent_glob(|g| g.is_some_and(|g| glob_has(g, cmd)))
}

/// Whether `cmd` is an entry of `glob`, a `|a|b|` list, in any case (#508). For a `cmd`
/// with no glob characters this is the test tmux's `#{m/i:*|cmd|*,glob}` makes: `|cmd|`
/// inside the glob, both sides folded, so an entry `Cursor` is the command `cursor` and
/// a glob with no closing bar has no entry. tmux's m/i reads a `*`, `?` or `[` in `cmd`
/// as a pattern, so a process titled `*` matches there. The board matches `cmd`
/// literally by design (#880).
fn glob_has(glob: &str, cmd: &str) -> bool {
    !cmd.is_empty() && glob.to_lowercase().contains(&format!("|{}|", cmd.to_lowercase()))
}

/// #301: the hooks marked the pane (`raw`, its @panestate) but no process in
/// it is an agent. With no agent list (the plugin not loaded) a live `claude`
/// cannot be told from a shell, so nothing is called ended.
pub fn ended(raw: &str, live: bool, glob_known: bool) -> bool {
    !raw.is_empty() && !live && glob_known
}

pub(crate) const SEP: char = '\u{1f}';

/// Split on `\037`, not tab: a tab in a cwd shifts every later field. tmux never
/// escapes format output, so free-form fields strip NL, TAB and US in-format;
/// `#{q:}` would pass control characters raw. A newline left in a row splits it, and
/// [`pane_listing`] reads a split row as cut at each read (#2718). Left raw: tmux's ids, numbers
/// and layout, the session and window names and the command, which `clean_name` refuses or escapes
/// with a control character in them (below), and options
/// only cockpit writes, each with a value that holds none: @panestate a state word
/// (`panestate::poll_call`), @cockpit_session an id `board::is_session_id` checked
/// (`hook::session::seen`), @cockpit_review a word (`plan` in hook/plugins/review_gate.rs and
/// `deliver` in scripts/lib/review-deliver.sh) and @cockpit_review_queued a buffer name
/// (`deliver`, and review-gate's drain, which names its copy, `hook::review::queued_named`).
const FIELDS: &str = concat!(
    "#{pane_id}\u{1f}#{session_name}:#{window_index}\u{1f}#{window_name}",
    // raw: tmux 3.8 cleans it (names.c:169-172, clean_name in tmux.c:303), cockpit.tmux:25 needs 3.8
    "\u{1f}#{pane_current_command}",
    "\u{1f}#{?#{@panestate},#{@panestate},-}",
    concat!("\u{1f}#{?#{@cockpit_title},", clean_option!("@cockpit_title"), ",-}"),
    concat!("\u{1f}#{?#{@panestate_msg},", clean_option!("@panestate_msg"), ",-}"),
    "\u{1f}#{?#{@cockpit_session},#{@cockpit_session},-}",
    concat!("\u{1f}", clean_option!("pane_current_path")),
    "\u{1f}#{pane_pid}",
    "\u{1f}#{?#{@cockpit_review},#{@cockpit_review},-}",
    "\u{1f}#{?#{@cockpit_review_queued},#{@cockpit_review_queued},-}",
    "\u{1f}#{window_id}",
    concat!("\u{1f}", clean_option!("@cockpit_dir")),
    // #313: Subs the hook's subagent count, Transcript the session's transcript, for its
    // subagents/ dir
    concat!("\u{1f}", clean_option!("@cockpit_subs")),
    concat!("\u{1f}", clean_option!("@cockpit_transcript")),
    // #460: Job the background job the poller bound a viewer pane to
    concat!("\u{1f}", clean_option!("@cockpit_job_name")),
    // #2116: AgentName an agent's name in the tab's own format, the plugin's @cockpit_agent_name
    // (scripts/lib/statusbar.conf), which holds the order: its session's name, else its folder's
    concat!("\u{1f}", clean_option!("E:@cockpit_agent_name")),
    // #448: JobSess the bound job's session, the poller's; the session of a pane that has none
    concat!("\u{1f}", clean_option!("@cockpit_job_session")),
    // #1343: Cwd the cwd the hooks saw last, which agent-state writes with @cockpit_dir. Last,
    // so no reader of Subs to JobSess moves.
    concat!("\u{1f}", clean_option!("@cockpit_cwd")),
    // #1409: Role the pane's name, which tmux-rename pane sets with -p. A format reads a
    // window's or the server's @cockpit_role too (format_find); cockpit sets neither, and a
    // name only shows, as on the tabs and borders. `cockpit-tui pane` reads -p. Last, so
    // no reader of Subs to Cwd moves.
    concat!("\u{1f}", clean_option!("@cockpit_role")),
    // #1600: Allowance the allowance scripts/agent-context writes from the status line. Last, so no
    // reader of Subs to Role moves.
    concat!("\u{1f}", clean_option!("@panestate_rl")),
    // #1601: Cfg the config dir the hooks saw, CfgUnseen their mark that the env scrub hid it.
    // Last, so no reader of Subs to Allowance moves.
    concat!("\u{1f}", clean_option!("@cockpit_cfg")),
    concat!("\u{1f}", clean_option!("@cockpit_cfg_unseen")),
    // #1691: PaneIndex the pane's index in its window, Layout its window's layout, and PathOdd,
    // 1 when the folder (Path) holds a \n, \t or \037, which Path turns into spaces, for a layout
    // save. A glob, not `m/r`, which compiles its regex again on every row (cockpit.tmux). Last,
    // so no reader of Subs to CfgUnseen moves.
    "\u{1f}#{pane_index}",
    "\u{1f}#{window_layout}",
    "\u{1f}#{m:*[\n\t\u{1f}]*,#{pane_current_path}}",
    // #1691: AutoRename, 1 when tmux names the window after its program; 0 for a name set by hand,
    // by `rename-window` or `new-window -n`, or with `automatic-rename` off, and for one a program
    // set with `\ek...\e\\` while `allow-rename` is on (tmux's input_exit_rename). A restore
    // matches a window whose name tmux does not set by its name, and one tmux names by the Claude
    // sessions its panes ran, or with none by its index (#2453). Last, so no reader of Subs to
    // PathOdd moves.
    "\u{1f}#{automatic-rename}",
    // #1691: ResumeDir the folder the session started in, which agent-state session writes with a
    // new id and at each launch of claude (#2077). Last, so no reader of Subs to AutoRename moves.
    concat!("\u{1f}", clean_option!("@cockpit_resume_dir")),
    // #1817: Bill the account the account mod bills the pane's model requests to, which
    // `accounts switch` writes. Last, so no reader of Subs to ResumeDir moves.
    concat!("\u{1f}", clean_option!("@cockpit_bill")),
    // #1738: PollErr why the agent view cannot poll, the global @cockpit_poll_err the poller and
    // the hooks write; a format reads the global for a pane with none (format_find), so every row
    // holds the same. Last, so no reader of Subs to Bill moves.
    concat!("\u{1f}", clean_option!("@cockpit_poll_err")),
    // #2671: Bg the tasks that hold the turn at the last Stop, for Pane::busy. Last, so no reader of
    // Subs to PollErr moves.
    concat!("\u{1f}", clean_option!("@cockpit_bg")),
    // #2673: Spent auto mode's spent mark (SPENT), only while it names the claude in
    // @cockpit_claude_pid, which tmux tests here (spent_mine). Last, so no reader of Subs to Bg
    // moves.
    concat!("\u{1f}#{?", spent_mine!(), ",", clean_option!("@cockpit_spent"), ",}"),
);

/// How many fields FIELDS has: tmux prints every one, so a row with fewer is no row of this
/// format (#1374). Each field opens `#{`, and a `\037` inside one is the one in
/// `clean_option!`'s class, `[\n\t\x1f]`, so the separators are the `\037`s before a `#`.
pub const FIELDS_N: usize = {
    let b = FIELDS.as_bytes();
    let (mut i, mut n) = (0, 1);
    while i + 1 < b.len() {
        if b[i] == 0x1f && b[i + 1] == b'#' {
            n += 1;
        }
        i += 1;
    }
    n
};

/// The slots of [`FIELDS`], in its order. A reader takes a field by its name, `f[Field::Win.i()]`,
/// so a field taken out of FIELDS takes its name out here and moves no other reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Id,
    Wher,
    Name,
    Cmd,
    State,
    Title,
    Msg,
    Sess,
    Path,
    Pid,
    Review,
    Queued,
    Win,
    Dir,
    Subs,
    Transcript,
    Job,
    AgentName,
    JobSess,
    Cwd,
    Role,
    Allowance,
    Cfg,
    CfgUnseen,
    PaneIndex,
    Layout,
    PathOdd,
    AutoRename,
    ResumeDir,
    Bill,
    PollErr,
    Bg,
    Spent,
}

impl Field {
    /// The field's place in a FIELDS row.
    pub const fn i(self) -> usize {
        self as usize
    }
}

const _: () = assert!(Field::Spent.i() + 1 == FIELDS_N, "Field names every FIELDS slot, in order");

/// #1248: true for every pane but cockpit's own popup: the first field of [`pane_listing`]'s rows,
/// not a `list-panes -f` filter, which tmux expands apart from the row, so a filter its time limit
/// cut would drop the row whole (#2700, #2718), and the popup test of `panestate`'s agent sum. On
/// tmux next-3.9 display-popup makes a modal floating pane, which a scan would list. Each cockpit
/// popup's command starts with `COCKPIT_POPUP=1 `, which #{pane_start_command} prints
/// double-quoted, so a user's own modal pane still counts. The flag is read as true or false:
/// tmux 3.8 prints 0 or 1, never empty. The scripts take the panes through `cockpit-tui panes`
/// (#2718), so the test has no shell copy.
pub const NOT_POPUP: &str = "#{?pane_modal_flag,#{?#{m:\"COCKPIT_POPUP=1 *,#{pane_start_command}},0,1},1}";

/// `-` back to empty. A sentinelled option whose real value is a bare `-` would
/// read as unset; none of these ever holds one.
fn unsentinel(s: &str) -> String {
    if s == "-" { String::new() } else { s.to_string() }
}

/// (pane id, pane pid, command): what a tree verdict is good for
type TreeKey = (String, String, String);

thread_local! {
    /// #301: whether an agent runs anywhere in a marked pane's process tree, by
    /// (pane id, pane pid, command): a new command or process asks again, else
    /// one `ps` per pane per [`GIT_TTL`] rather than one per tick.
    static TREES: std::cell::RefCell<HashMap<TreeKey, (Instant, bool)>> = std::cell::RefCell::default();
    /// each pane's last `ended`, so a flip is logged once
    static ENDED: std::cell::RefCell<HashMap<String, bool>> = std::cell::RefCell::default();
}

fn tree_cached(key: (&str, &str, &str), look: impl FnOnce() -> bool) -> bool {
    let key = (key.0.to_string(), key.1.to_string(), key.2.to_string());
    TREES.with(|c| {
        let mut c = c.borrow_mut();
        c.retain(|_, (t, _)| t.elapsed() < GIT_TTL);
        if let Some((_, v)) = c.get(&key) {
            return *v;
        }
        let v = look();
        c.insert(key, (Instant::now(), v));
        v
    })
}

/// One line when a pane turns ended or back, with what found the agent
/// (`command`, `tree`) or `none`, so a false "ended" can be traced.
fn log_ended_flip(p: &Pane, live_by: &str) {
    let was = ENDED.with(|c| c.borrow_mut().insert(p.id.clone(), p.ended));
    if was.unwrap_or(false) != p.ended {
        log(&format!(
            "fleet ended-flip pane={} ended={} live_by={live_by} cmd={:?} pid={}",
            p.id, p.ended, p.cmd, p.pid
        ));
    }
}

/// `Err` says why there is no list, not "no agents": [`UNREACHABLE`] for a tmux call that failed,
/// as `--rows` and `--json` have said, or a listing tmux cut at each read in its own words
/// ([`ReadFail::Listing`], #2718).
pub fn list_panes() -> Result<Vec<Pane>, String> {
    list_fleet(GIT_WAIT, true).map(|f| f.panes).map_err(|e| match e {
        ReadFail::Call { .. } => UNREACHABLE.to_string(),
        ReadFail::Listing(why) => why,
    })
}

/// One fleet read ([`list_fleet`]).
#[derive(Default)]
pub struct Fleet {
    pub panes: Vec<Pane>,
    /// every tmux session name off the read, agents or not: a session always holds a pane, so
    /// these are all of them
    pub sessions: std::collections::BTreeSet<String>,
    /// #1738: why the agent view cannot poll, `@cockpit_poll_err` (docs/reference/states.md);
    /// "" while it is unset
    pub poll_err: String,
    /// #2876: how long each part of the read took
    pub parts: Parts,
}

/// #2876: how long each part of one board fetch took, for its slow-fetch line in tui.log. An
/// option read counts in `options` only, wherever in the fetch it ran.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    /// the list-panes read ([`pane_listing`])
    pub list: Duration,
    /// the reads of [`KeptOption`]s
    pub options: Duration,
    /// the accounts ([`accounts::listed`], the pool read included) and their transcript roots
    pub accounts: Duration,
    /// every row's Pane: its process tree, session, transcript and subagents
    pub rows: Duration,
    /// the captures the board draws
    pub previews: Duration,
}

impl Parts {
    /// The parts as tui.log prints them, each in whole ms, then `other`: the time of `took`, the
    /// whole job, that no part names.
    pub fn line(&self, took: Duration) -> String {
        let named = self.list + self.options + self.accounts + self.rows + self.previews;
        format!(
            "list-panes={}ms options={}ms accounts={}ms rows={}ms previews={}ms other={}ms",
            self.list.as_millis(),
            self.options.as_millis(),
            self.accounts.as_millis(),
            self.rows.as_millis(),
            self.previews.as_millis(),
            took.saturating_sub(named).as_millis()
        )
    }
}

/// #2876: now and this thread's option time so far, for [`spent`].
fn mark() -> (Instant, Duration) {
    (Instant::now(), OPTION_TIME.get())
}

/// #2876: the time since `m` ([`mark`]), less the option reads in it, which [`Parts`] counts apart.
fn spent((t0, o0): (Instant, Duration)) -> Duration {
    t0.elapsed().saturating_sub(OPTION_TIME.get().saturating_sub(o0))
}

/// `list_panes`, plus the sessions and `@cockpit_poll_err` off the same read ([`Fleet`]), off
/// the one pane listing ([`pane_listing`], #2718). A list-panes call that fails gives the
/// [`ReadFail::Call`] that names it, `list-panes` (#2378), and a listing tmux cut at each read
/// gives [`ReadFail::Listing`], as a row cut short would leave its pane out. `wait` is how long it
/// waits for the git scans it starts ([`fill_git_at`]): the board passes none, as its next read
/// takes what lands. `read_subs` is whether it reads each pane's subagent files ([`fill_subs`]):
/// the board's fetch does not, as its subagent thread does (#2876). The fleet holds how long each
/// part took ([`Parts`]), its previews none.
pub fn list_fleet(wait: Duration, read_subs: bool) -> Result<Fleet, ReadFail> {
    let _pass = ReadPass::begin();
    let (start, mut parts) = (mark(), Parts::default());
    let rows = pane_listing("fleet listing", FIELDS, SEP).map_err(|e| match e {
        Reread::Tmux(err) => ReadFail::Call {
            word: "list-panes".into(),
            err,
        },
        e => ReadFail::Listing(listing_why(e)),
    })?;
    parts.list = spent(start);
    let mut sessions = std::collections::BTreeSet::new();
    // #1738: the global every row holds; none with no row
    let mut poll_err = "";
    let (mut procs_t, mut skipped) = (None, 0);
    let (mut ps, mut dirs) = (vec![], vec![]);
    // read once at each fetch, for every pane's name and transcript, so a folder made while the
    // board runs is named at the next (#1814)
    let at = mark();
    let accounts = accounts::listed();
    let roots = transcript::roots(&accounts);
    parts.accounts = spent(at);
    let at = mark();
    for l in &rows {
        let f: Vec<&str> = l.split(SEP).collect();
        // tmux prints every field of FIELDS, so a row short of one is not this format (#1374)
        if f.len() < FIELDS_N {
            continue;
        }
        // #2544: a row whose pane or window id breaks its rule is no pane's: dropped and counted
        if !row_ids_ok(&f) {
            skipped += 1;
            continue;
        }
        poll_err = f[Field::PollErr.i()];
        // `session:window`; a session name never holds a `:` (tmux swaps it)
        sessions.insert(
            f[Field::Wher.i()]
                .rsplit_once(':')
                .map_or(f[Field::Wher.i()], |(s, _)| s)
                .to_string(),
        );
        let Some((mut p, live_by)) = row_pane(&f, &mut procs_t, true) else {
            continue;
        };
        log_ended_flip(&p, live_by);
        if p.sess.is_empty() {
            p.sess = find_session(&p.pid, &mut procs_t);
        }
        dirs.push(work_candidates(&mut p, &f, &roots));
        p.account = if accounts.len() > 1 { account_of(&f, &accounts) } else { None };
        p.allow = allowance(f[Field::Allowance.i()]);
        p.spent = spent_live(f[Field::Spent.i()], sessions::now());
        fill_subs(&mut p, &f, &roots, read_subs);
        ps.push(p);
    }
    parts.rows = spent(at);
    skipped_rows("fleet list-panes", skipped);
    // #492: the answer comes later, from a thread of its own; this fetch never waits on it
    agents::flush();
    fill_git(&mut ps, &dirs, wait);
    ps.sort_by_key(|p| p.state);
    parts.options = OPTION_TIME.get().saturating_sub(start.1);
    Ok(Fleet {
        panes: ps,
        sessions,
        poll_err: poll_err.to_string(),
        parts,
    })
}

/// What [`row_pane`] returns: the Pane and what found the agent.
type RowPane = Option<(Pane, &'static str)>;

/// One FIELDS row to its Pane, or `None` when the row is not an agent's: the
/// board's agent test. Shared by the fetch and `workdir` (#500), so the two
/// cannot disagree on which panes are agents. The second value names what found
/// the agent, for the ended-flip log. `want_ended` false skips what only `ended`
/// needs (#507): a marked pane is an agent's without its process tree, so a
/// caller that never reads `ended` forks no `ps` for it, and gets `ended` false.
fn row_pane(f: &[&str], procs_t: &mut Option<Procs>, want_ended: bool) -> RowPane {
    // the floor list_fleet names
    if f.len() < FIELDS_N {
        return None;
    }
    // A pane carrying @panestate counts whatever it runs: the hooks are the
    // source of truth, and a wrapper hides `claude` behind its own argv0.
    let raw = unsentinel(f[Field::State.i()]);
    // The list once for the row. While it is unread the row keeps no tree verdict and is not
    // ended, so a read that answers mid-row cannot pair a tree walked with no list with an
    // `ended` judged with one.
    let listed = agents_listed();
    // The name is a fast path that skips the `ps` fork; the tree decides.
    let by_cmd = agentish(f[Field::Cmd.i()]);
    let mut in_tree = || lineage(f[Field::Pid.i()], procs_t).iter().any(|(_, c)| agentish(c));
    // #301: a marked pane's verdict is cached, or every ended row forks `ps` each tick
    let by_tree = !by_cmd
        && if raw.is_empty() {
            in_tree()
        } else {
            want_ended && listed.is_some() && tree_cached((f[Field::Id.i()], f[Field::Pid.i()], f[Field::Cmd.i()]), in_tree)
        };
    let live = by_cmd || by_tree;
    if raw.is_empty() && !live {
        return None;
    }
    let p = Pane {
        id: f[Field::Id.i()].into(),
        wher: f[Field::Wher.i()].into(),
        name: f[Field::Name.i()].into(),
        cmd: f[Field::Cmd.i()].into(),
        state: raw.as_str().into(),
        title: unsentinel(f[Field::Title.i()]),
        msg: unsentinel(f[Field::Msg.i()]),
        // #448: a viewer bound to a background job runs no hook, so it has no session
        // of its own; the job's, which the poller records, finds the job's transcript
        sess: match unsentinel(f[Field::Sess.i()]) {
            s if s.is_empty() => f[Field::JobSess.i()].to_string(),
            s => s,
        },
        path: f[Field::Path.i()].into(),
        pid: f[Field::Pid.i()].into(),
        review: unsentinel(f[Field::Review.i()]),
        queued: unsentinel(f[Field::Queued.i()]),
        win: f[Field::Win.i()].into(),
        ended: want_ended && ended(&raw, live, listed == Some(true)),
        // a pane title, so untrusted: control and bidi characters go
        job: crate::pick::clean(f[Field::Job.i()]).trim().to_string(),
        agent_name: name_of(f[Field::AgentName.i()]),
        role: role_of(f),
        bg: bg_of(f[Field::Bg.i()]),
        ..Default::default()
    };
    let by = if by_cmd {
        "command"
    } else if by_tree {
        "tree"
    } else {
        "none"
    };
    Some((p, by))
}

/// Reads `p`'s transcript, found under `roots` ([`transcript::roots`]), into it and returns its
/// work dir's candidates (#452, #1343). `f` is a whole FIELDS row: the floor before this lets no
/// shorter one through (#1374).
fn work_candidates(p: &mut Pane, f: &[&str], roots: &[std::path::PathBuf]) -> Candidates {
    let (transcript_cwd, active) = read_transcript(p, f[Field::Transcript.i()], roots);
    Candidates {
        transcript_cwd,
        active,
        pane_cwd: p.path.clone(),
        ..row_options(f)
    }
}

/// #1984: `p`'s subagents off its FIELDS row `f`: the hook's count, `@cockpit_subs` (Field::Subs),
/// read by [`subagents::hook_count`] (#2029), and the files of its session's `subagents/` dir,
/// which [`subagents::dir_of`] finds under `roots` ([`transcript::roots`]) by `@cockpit_transcript`
/// (Field::Transcript), the session and the cwd, read now when `read`, else left to the board's
/// subagent thread and marked ([`Pane::subs_unread`], #2876). [`agent_at`], `accounts switch`'s
/// read, and `--json` and `--rows` read them, for [`Pane::subs_running`].
fn fill_subs(p: &mut Pane, f: &[&str], roots: &[std::path::PathBuf], read: bool) {
    p.subs_n = subagents::hook_count(&p.id, f[Field::Subs.i()]);
    if let Some(d) = subagents::dir_of(roots, f[Field::Transcript.i()], &p.sess, &p.path) {
        if read {
            p.subs = subagents::read(&d, sessions::now());
        } else if d.is_dir() {
            // a session with no subagents folder has none to read: nothing is unread
            p.subs_unread = Some(d);
        }
    }
}

/// `declared` and `hook_cwd` off a FIELDS row's @cockpit_dir (Field::Dir) and @cockpit_cwd
/// (Field::Cwd).
fn row_options(f: &[&str]) -> Candidates {
    Candidates::from_options(f[Field::Dir.i()], f[Field::Cwd.i()])
}

/// #1601: the pane's account in `listed` off a FIELDS row's @cockpit_cfg (Field::Cfg) and
/// @cockpit_cfg_unseen (Field::CfgUnseen), for a pane whose hooks recorded them: one @panestate
/// (Field::State) marks, or, with @panestate unset as the hooks leave it for `off` (SessionStart,
/// SessionEnd, idle_prompt), `interrupted` and `input-ended`, a pane whose claude session runs
/// (Field::Cmd, Field::State and Field::Sess, [`session_runs`], #2013, #2039). Each row here passed
/// [`row_pane`], whose agent test is the rule's own, @panestate set, an agentish command or an
/// agent in the process tree, so the rule is asked with `tree` true (#2050). That gives the answer
/// the tree's own verdict would: [`one_row`] does not keep it. None for any other pane: one whose
/// claude ended and that runs another agent, as SessionEnd leaves the session id and the dir
/// behind, one whose @cockpit_session is no session id, or a claude whose hooks never ran, which
/// has no dir on record, not the default. A claude started where an older one ended is named by the
/// ended session's account until its SessionStart hook records its own dir. A claude behind a
/// wrapper, whose pane runs a shell, is named none while @panestate is unset. The fetch reads it to
/// draw it, and [`account_bill_at`] for auto mode (#1603), each through [`account_of`], which puts
/// the account mod's bill in its place (#1817).
fn login_of(f: &[&str], listed: &[(String, std::path::PathBuf)]) -> Option<String> {
    // true: the row passed row_pane, whose test is the rule's @panestate, command or tree (#2050)
    let live = session_runs(f[Field::Cmd.i()], f[Field::State.i()], true, false, &unsentinel(f[Field::Sess.i()]));
    if unsentinel(f[Field::State.i()]).is_empty() && !live {
        None
    } else {
        accounts::name_of(listed, f[Field::Cfg.i()], cfg_unseen(f[Field::CfgUnseen.i()]))
    }
}

/// #1817: the account that pays for a pane's model requests, off a FIELDS row: the bill
/// @cockpit_bill (Field::Bill), which `accounts switch` writes for the account mod, else the login
/// account [`login_of`] names. [`billed`] decides. The switch, auto mode and the closing edge read
/// it.
fn account_of(f: &[&str], listed: &[(String, std::path::PathBuf)]) -> Option<String> {
    login_of(f, listed).and_then(|login| billed(login, &unsentinel(f[Field::Bill.i()]), listed))
}

/// #1817: `login` for a pane with no bill, else the bill `bill` when it names an account of
/// `listed`. A bill that names none is `None`: the board cannot tell which account pays.
fn billed(login: String, bill: &str, listed: &[(String, std::path::PathBuf)]) -> Option<String> {
    if bill.is_empty() {
        return Some(login);
    }
    listed.iter().any(|(n, _)| n == bill).then(|| bill.to_string())
}

/// Whether `mark`, the hooks' @cockpit_cfg_unseen (Field::CfgUnseen), says they saw no config dir,
/// so the default is not assumed (#1601): `1` when the env scrub hid it, `bad` when it holds a
/// control character (crate::panestate's SCRUB_MARK and CFG_BAD_MARK, #1996). [`account_of`]'s and
/// [`session_cfg`]'s.
fn cfg_unseen(mark: &str) -> bool {
    matches!(mark, "1" | "bad")
}

/// #2003: the config dir of the pane's last claude session, off its session id `session`
/// (@cockpit_session), the hooks' mark `unseen` (@cockpit_cfg_unseen) and the dir they recorded,
/// `cfg` (@cockpit_cfg, empty for Claude Code's default). That is `cfg` when the pane holds a
/// session id ([`crate::board::is_session_id`], #2039) and the dir is not marked unseen, else
/// `None`. The test is not @panestate: the hooks unset it for `off` (SessionStart, SessionEnd,
/// idle_prompt), `interrupted` and `input-ended`, while the dir stays the session's. The layout
/// save's ([`LayoutPane::cfg`]) and the board's `o` (`resume::pane_words`).
pub(crate) fn session_cfg<'a>(session: &str, unseen: &str, cfg: &'a str) -> Option<&'a str> {
    (crate::board::is_session_id(session) && !cfg_unseen(unseen)).then_some(cfg)
}

/// #2039: whether the claude session a pane's hooks recorded still runs in it, the one rule of "a
/// session runs". Its command `cmd` is Claude Code's by [`agentid::is_claude`], and its
/// @cockpit_session, `session`, is a session id by [`crate::board::is_session_id`]. The agent test
/// is the rule's own (#2050): its @panestate `panestate` set or `cmd` agentish
/// ([`marked_or_agentish`]), or `tree`, an agent its caller found in the pane's process tree.
/// Claude Code's SessionStart hook saves the id and SessionEnd leaves it, so a pane whose claude
/// ended and that runs codex holds the id but runs no session. [`account_of`]'s, with `tree` true,
/// and the layout read's, for a save, a plan and `cockpit-tui resume` ([`LayoutPane::claude_session`],
/// #2048, #2860), with [`row_pane`]'s verdict as `tree` (#2159).
/// `wrapped` is a claude the layout read found first among the agents in the pane's tree, behind
/// a wrapper that tmux names the pane by ([`tree_claude`], #2169). Its other callers pass false.
pub(crate) fn session_runs(cmd: &str, panestate: &str, tree: bool, wrapped: bool, session: &str) -> bool {
    let agent = marked_or_agentish(panestate, cmd) || tree;
    (agentid::is_claude(cmd, agent) || agent && wrapped) && crate::board::is_session_id(session)
}

/// The half of a pane's agent test that reads no process tree: its @panestate `panestate` set,
/// where a FIELDS `-` is unset ([`unsentinel`]), or an agentish command `cmd`. [`session_runs`]'
/// (#2050), whose `tree` is the other half.
fn marked_or_agentish(panestate: &str, cmd: &str) -> bool {
    !unsentinel(panestate).is_empty() || agentish(cmd)
}

/// The pane's name off a FIELDS row's @cockpit_role (Field::Role), #1409. The setter allows only
/// letters, digits, `-`, `_` and `/`, but a user's own set-option can put anything there.
fn role_of(f: &[&str]) -> String {
    crate::pick::clean(f[Field::Role.i()]).trim().to_string()
}

/// The board's facts on one pane's agent, for the panel's Explain (#1353). Agent text,
/// so it stays in memory: never written to a tmux option.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentFacts {
    /// [`State::as_str`]: `""` when the board does not know it
    pub state: String,
    pub doing: String,
    pub asked: String,
    pub model: String,
}

/// The folder a pane works in (#2467), by [`row_work`] off [`pane_row`]'s read, with `dir`, the
/// pane's `@cockpit_dir`, and `cwd`, its `pane_current_path`, for the plain rule. The panel's
/// capture, the window `accounts start` opens (#1724) and the pane `accounts switch` restarts
/// (#1725) take it so. One [`ReadPass`], so the agent test and the check of the agent list take
/// one answer. `cockpit-tui workdir` (#500) takes the same rule off one read ([`workdir_read`]),
/// and the info screen takes [`row_work`] off the row it reads for its agent test.
/// lib/workdir.sh's pane_workdir asks `workdir` for every shell reader.
pub fn pane_work(pane: &str, cwd: &str, dir: &str) -> Result<(workdir::WorkDir, Option<AgentFacts>), &'static str> {
    let _pass = ReadPass::begin();
    let row = pane_row(pane);
    row_work(row, agents_read(), dir, cwd)
}

/// The folder of a pane off [`pane_row`]'s answer `row` (#2467): an agent's by [`agent_work`] when
/// that folder is on disk (#507), with its facts, else [`plain_work`]'s off `dir` and `cwd`. A
/// read tmux did not answer is its `Err`, as no folder is known. A pane `pane_row` gives no row
/// for is no agent's by a test that needs the agent list, as a pane marked with @panestate is an
/// agent's without it. So when `listed`, [`agents_read`]'s answer in the same pass, says the list
/// is unread, that pane's folder is not known, and the `Err` is why. A row's answer stands
/// whatever the list's.
pub(crate) fn row_work(
    row: Result<Option<(Pane, Vec<String>)>, &'static str>,
    listed: Result<(), &'static str>,
    dir: &str,
    cwd: &str,
) -> Result<(workdir::WorkDir, Option<AgentFacts>), &'static str> {
    let Some((p, f)) = row? else {
        listed?;
        return Ok((plain_work(dir, cwd), None));
    };
    let f: Vec<&str> = f.iter().map(String::as_str).collect();
    let (work, agent) = agent_work(p, &f, &transcript::roots(&accounts::listed())).unzip();
    Ok((work.unwrap_or_else(|| plain_work(dir, cwd)), agent))
}

/// The folder of a pane that is no agent's, or an agent's whose folder is not on disk (#2467):
/// `dir`, the pane's `@cockpit_dir`, when it is an absolute path to a folder (`workdir::holds`),
/// else `cwd`, the pane's `pane_current_path`, unchecked, as tmux gives a dead pane none.
/// `@cockpit_cwd` is a claude's hook cwd, stale once that claude is gone, so it is never read here.
fn plain_work(dir: &str, cwd: &str) -> workdir::WorkDir {
    workdir::choose(&Candidates {
        declared: dir.to_string(),
        pane_cwd: cwd.to_string(),
        ..Default::default()
    })
}

/// Why [`workdir_read`] gives no folder. `cockpit-tui workdir` exits 4 for the first and 3 for the
/// second.
pub enum NoWorkdir {
    /// Another pane, or none, answered the read: tmux takes `-t` quietly ([`pane_answer`]).
    Gone,
    /// tmux did not answer the read, gave a row short of FIELDS (#1374), or did not answer the read
    /// of the agent list ([`agents_read`]), without which the agent test would take an agent's pane
    /// for no agent's and give it the plain rule's folder.
    Unread,
}

/// [`pane_work`]'s folder off one FIELDS read (#2467), which holds the pane's id, `@cockpit_dir`
/// and cwd, with [`workdir_tail`]'s cwd after it, so no second read can fail between the agent
/// test and the folder: an agent's by the board's per-row code, any other pane's, or an agent's
/// whose folder is not on disk, by [`plain_work`]. The agent list is read in the same pass, once,
/// and an unread one is [`NoWorkdir::Unread`], as [`label_of`] refuses it.
pub fn workdir_read(pane: &str) -> Result<workdir::WorkDir, NoWorkdir> {
    // a pass of its own: the agent test asks for the agent list once for the row (#2371)
    let _pass = ReadPass::begin();
    let fmt = format!("{FIELDS}{}", workdir_tail());
    let out = tmux(&["display-message", "-p", "-t", pane, &fmt]).ok_or(NoWorkdir::Unread)?;
    // A missing pane exits 0 with every field empty: [`pane_answer`] is the test, before the agent
    // test can fork `ps` for a pid that is not there.
    pane_answer(pane, &out).ok_or(NoWorkdir::Gone)?;
    // The one newline is tmux's. FIELDS' fields hold no US, so the cwd, last, is the rest whole.
    let row: Vec<&str> = out.strip_suffix('\n').unwrap_or(&out).splitn(FIELDS_N + 1, SEP).collect();
    let (f, cwd) = match row.split_last() {
        Some((cwd, f)) if f.len() >= FIELDS_N => (f, *cwd),
        _ => return Err(NoWorkdir::Unread),
    };
    agents_read().map_err(|_| NoWorkdir::Unread)?;
    let agent = row_pane(f, &mut None, false).and_then(|(p, _)| agent_work(p, f, &transcript::roots(&accounts::listed())));
    Ok(agent.map_or_else(|| plain_work(f[Field::Dir.i()], cwd), |(w, _)| w))
}

/// What [`workdir_read`] reads after FIELDS: the pane's cwd as the info screen's format reads it,
/// [`blank_us`], so a tab or a newline in a folder's name comes back whole, where FIELDS' cwd
/// turns it into a space (#1189). Last in the row, it takes the rest and shifts no field.
pub fn workdir_tail() -> String {
    format!("{SEP}{}", blank_us("#{pane_current_path}"))
}

/// The format `f` with each US byte a space, and every other byte as tmux gives it: a US would
/// split a row's field in two. The info screen's format reads its fields so.
pub(crate) fn blank_us(f: &str) -> String {
    format!("#{{s/{SEP}/ /:{f}}}")
}

/// An agent's folder and facts off its FIELDS row `f`, which [`row_pane`] gave `p` for, its
/// transcript found under `roots` ([`transcript::roots`]), or `None` when that folder is not on
/// disk (#507). It never runs `claude agents` (hundreds of ms): a pane with no @cockpit_session has
/// no transcript to read.
fn agent_work(mut p: Pane, f: &[&str], roots: &[std::path::PathBuf]) -> Option<(workdir::WorkDir, AgentFacts)> {
    let w = workdir::choose(&work_candidates(&mut p, f, roots));
    // #507: a dir that is not on disk (removed, or a name tmux's lossy decode
    // changed) is no dir: a script must not cd into it
    let facts = AgentFacts {
        state: p.state.as_str().to_string(),
        doing: p.doing,
        asked: p.asked,
        model: p.model,
    };
    std::path::Path::new(&w.dir).is_dir().then_some((w, facts))
}

/// What a pane runs, as a layout save keeps it (#1691), by the panel's window kind
/// ([`crate::panel::capture::window_kind`]): Claude Code by the shared rule and ssh, each with
/// the argv of the job in the pane's foreground, or anything else, which a restore starts as a
/// shell. Of the kind's ssh-like commands only ssh: #1691 restores ssh panes by their argv,
/// and leaves other programs out; mosh's `mosh-client` takes its key from `MOSH_KEY`, not argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runs {
    /// The argv of the job in the pane's foreground, its program first. `None` where it cannot be
    /// read: no /proc, an argv with no first word, with an empty first or second one, not UTF-8,
    /// 1 MiB or longer, or changed while it was read, or a job that is not Claude Code, as when a
    /// claude ended and its shell is back.
    Claude(Option<Vec<String>>),
    /// `None` where the argv cannot be read: no /proc, or the foreground job is no ssh.
    Ssh(Option<Vec<String>>),
    Other,
}

/// One pane as a layout save keeps it (#1691), off the board's own list-panes read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutPane {
    pub session: String,
    pub window: u32,
    pub window_name: String,
    /// `#{pane_id}`, as `%7`
    pub id: String,
    /// `#{window_layout}`, the same on each pane of the window
    pub layout: String,
    /// Whether tmux names the window after its program (`#{automatic-rename}`); false for a
    /// name set by hand, by `rename-window` or `new-window -n`, with `automatic-rename` off, or
    /// by a program's `\ek...\e\\` while `allow-rename` is on
    pub auto_name: bool,
    pub pane: u32,
    /// `#{pane_current_path}`; `None` when it holds a \n, \t or \037, which the read cannot
    /// carry whole, and when it is empty: tmux could not read the folder, as for a dead pane (#2689)
    pub cwd: Option<String>,
    pub runs: Runs,
    /// #2169: the wrapper the pane's claude runs under, when tmux names the pane by another program
    /// and the claude is the first agent in its tree ([`tree_claude`]). `None` with no wrapper,
    /// `Err` with why it could not be read.
    pub wrapper: Option<Result<Wrapper, String>>,
    /// #2512: the variables a claude that tmux names the pane by got that its shell was not started
    /// with, as an alias, a shell function or `env VAR=x claude` gives them ([`shell_env_of`]).
    /// `None` for any other pane, `Err` with why they could not be read.
    pub shell_env: Option<Result<Vec<String>, String>>,
    /// The session the pane's claude runs, its `@cockpit_session`. `None` for a pane that runs no
    /// Claude Code or holds no session id: the option outlives its claude. [`session_runs`] decides
    /// it (#2048).
    pub claude_session: Option<String>,
    /// `@cockpit_cfg`, the config dir the hooks saw, empty for Claude Code's default (#1601).
    /// `None` when they recorded none for the pane's session: it holds no session id, or they
    /// marked the dir unseen, as they do for a dir with a control character
    /// (docs/reference/states.md). [`session_cfg`] decides it (#2003).
    pub cfg: Option<String>,
    /// `@cockpit_role`, the pane's own name (#1408), cleaned as the board shows it
    pub role: String,
    /// `@cockpit_resume_dir`, the folder the session started in (Field::ResumeDir); `None` when
    /// unset
    pub resume_dir: Option<String>,
}

/// Why [`pane_listing`] gave no rows, in words: [`cut_words`] for a listing tmux cut at each
/// read, tmux's own for a call that failed, and the fault's for one [`Parsed::Bad`] names. Goto's
/// and msg's list of the panes ([`pane_dirs`]), the accounts' ([`agents_on`]), the fleet's
/// ([`list_fleet`]), the sessions list (`sessions::fetch`), and the sweep's list of config dirs
/// (`poll::ensure_dirs`) pass it on. A caller with a rule of its own for one arm takes that arm
/// first and hands the rest here. The poller's tick (`poll::tick`) words the same errors its own
/// way: a cut keeps the parse's words, `tmux cut the pane listing`, not [`cut_words`], and each
/// arm also tells whether the tick ends late.
pub(crate) fn listing_why(e: Reread) -> String {
    match e {
        Reread::Cut(_) => cut_words("pane listing"),
        Reread::Tmux(e) => e.to_string(),
        Reread::Bad(why) => why,
    }
}

/// Why [`layout_panes`] gave no panes.
#[derive(Debug)]
pub enum Unlisted {
    /// tmux's format time limit cut the listing at each read: [`cut_words`]
    Cut,
    /// the read that failed, or an agent list that is empty
    Failed(String),
}

impl std::fmt::Display for Unlisted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unlisted::Cut => f.write_str(&cut_words("pane listing")),
            Unlisted::Failed(why) => f.write_str(why),
        }
    }
}

/// Every pane but cockpit's own popups, for a layout save and `resume`, and how many it left out,
/// off [`pane_listing`]. `Err` says tmux cut the listing at each read, or names the read that
/// failed, or an agent list that is empty ([`agents_named`], #2066): without the list, a claude
/// with no @panestate would be saved as a shell.
pub fn layout_panes() -> Result<(Vec<LayoutPane>, usize), Unlisted> {
    let rows = pane_listing("layout listing", FIELDS, SEP).map_err(|e| match e {
        Reread::Cut(_) => Unlisted::Cut,
        Reread::Tmux(_) => Unlisted::Failed(UNREACHABLE.into()),
        Reread::Bad(why) => Unlisted::Failed(why),
    })?;
    agents_read().map_err(|e| Unlisted::Failed(e.into()))?;
    agents_named().map_err(|e| Unlisted::Failed(e.into()))?;
    Ok(layout_rows(&rows))
}

/// [`layout_panes`]' parse of [`pane_listing`]'s `rows`. A row that opens with a pane id but
/// does not parse is left out and counted. The rows share one [`Procs`], so the agent test forks
/// at most one `ps` for the list (#2159).
fn layout_rows(rows: &[String]) -> (Vec<LayoutPane>, usize) {
    let (mut panes, mut left_out, mut procs_t) = (vec![], 0, None);
    for row in rows.iter().map(|l| l.split(SEP).collect::<Vec<_>>()) {
        match layout_pane(&row, &mut procs_t) {
            Some(p) => panes.push(p),
            None if crate::board::is_pane_id(row[Field::Id.i()]) => left_out += 1,
            None => {}
        }
    }
    (panes, left_out)
}

/// One row's [`LayoutPane`]. What it runs and its session follow the board's agent test
/// ([`row_pane`], #2159), whose walk of a tree reads `procs_t` ([`lineage`]).
fn layout_pane(f: &[&str], procs_t: &mut Option<Procs>) -> Option<LayoutPane> {
    // exactly: a \037 printed raw adds a field and moves every later one
    if f.len() != FIELDS_N || !crate::board::is_pane_id(f[Field::Id.i()]) {
        return None;
    }
    // tmux refuses `:` in a session name, so the last one ends it
    let (session, window) = f[Field::Wher.i()].rsplit_once(':')?;
    let agent = row_pane(f, procs_t, false).is_some();
    // #2169: tmux names a wrapper's pane by the wrapper, so its claude is looked for in the tree
    let wrapped = (agent && !agentid::claude_cmd(f[Field::Cmd.i()]))
        .then(|| tree_claude(f[Field::Pid.i()], procs_t))
        .flatten();
    let (runs, wrapper, shell_env) = match (&wrapped, crate::panel::capture::window_kind(f[Field::Cmd.i()], agent)) {
        (Some(pid), _) => (Runs::Claude(claude_argv_at(pid)), wrapper_of(f[Field::Pid.i()], pid), None),
        // #1691: the pane's session id was read from tmux before the job, so when a new claude
        // starts in between, its argv is taken for the old session's
        (None, "claude") => {
            let job = fg_job(f[Field::Pid.i()]);
            let env = shell_env_of(f[Field::Pid.i()], job.as_deref());
            (Runs::Claude(job.as_deref().and_then(claude_argv_at)), None, Some(env))
        }
        (None, "ssh") if is_ssh(f[Field::Cmd.i()]) => (Runs::Ssh(ssh_argv(f[Field::Pid.i()])), None, None),
        _ => (Runs::Other, None, None),
    };
    let id = unsentinel(f[Field::Sess.i()]);
    let cfg = session_cfg(&id, f[Field::CfgUnseen.i()], f[Field::Cfg.i()]).map(String::from);
    let claude_session = session_runs(f[Field::Cmd.i()], f[Field::State.i()], agent, wrapped.is_some(), &id).then_some(id);
    Some(LayoutPane {
        session: session.to_string(),
        window: window.parse().ok()?,
        window_name: f[Field::Name.i()].to_string(),
        id: f[Field::Id.i()].to_string(),
        layout: f[Field::Layout.i()].to_string(),
        // tmux prints a flag as 1 or 0; anything else is no row of this format
        auto_name: match f[Field::AutoRename.i()] {
            "1" => true,
            "0" => false,
            _ => return None,
        },
        pane: f[Field::PaneIndex.i()].parse().ok()?,
        // a mark that is not 0 says the folder lost a \n, \t or \037 to the read, and an empty
        // one is a folder tmux could not read (#2689)
        cwd: (f[Field::PathOdd.i()] == "0" && !f[Field::Path.i()].is_empty()).then(|| f[Field::Path.i()].to_string()),
        runs,
        wrapper,
        shell_env,
        claude_session,
        cfg,
        role: role_of(f),
        resume_dir: (!f[Field::ResumeDir.i()].is_empty()).then(|| f[Field::ResumeDir.i()].to_string()),
    })
}

/// ssh, the one remote command a layout save keeps the argv of ([`Runs`]), and the command a
/// restore waits for an ssh pane to run (#1796).
pub(crate) fn is_ssh(cmd: &str) -> bool {
    cmd_base(cmd) == "ssh"
}

/// The most that is read of a cmdline. One this long is cut.
const CMDLINE_MAX: u64 = 1 << 20;

/// `/proc/<pid>/<name>`, at most `max` bytes of it; `None` where it cannot be read. Its files are
/// the kernel's, so no symlink or FIFO can stand in for one. An environment may hold bytes that are
/// not UTF-8, a folder's name in PWD (#1750).
fn proc_bytes(pid: &str, name: &str, max: u64) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    File::open(format!("/proc/{pid}/{name}")).ok()?.take(max).read_to_end(&mut v).ok()?;
    Some(v)
}

/// [`proc_bytes`] as text; `None` where it cannot be read or is not UTF-8.
fn proc_file(pid: &str, name: &str, max: u64) -> Option<String> {
    String::from_utf8(proc_bytes(pid, name, max)?).ok()
}

/// The pid of the job in the foreground of the pane's terminal, the one tmux names the pane by:
/// the pane process's tpgid, that group's leader. `None` without /proc. The job can move on
/// after tmux's read, so each caller checks it is the kind it wants.
fn fg_job(pane_pid: &str) -> Option<String> {
    let stat = proc_file(pane_pid, "stat", 4096)?;
    agents::stat_field(&stat, 5).filter(|t| agents::all_digits(t)).map(String::from)
}

/// The arguments in a cmdline. Each one ends in a NUL, so an empty last one is kept.
fn argv_of(cmdline: &str) -> Vec<String> {
    cmdline.split_terminator('\0').map(String::from).collect()
}

/// The foreground job's argv when its own command is ssh ([`fg_job`]).
fn ssh_argv(pane_pid: &str) -> Option<Vec<String>> {
    let argv = argv_of(&proc_file(&fg_job(pane_pid)?, "cmdline", CMDLINE_MAX)?);
    is_ssh(argv.first()?).then_some(argv)
}

/// The argv of process `pid` when it is Claude Code ([`claude_argv_by`]).
fn claude_argv_at(pid: &str) -> Option<Vec<String>> {
    claude_argv_by(|name, max| proc_file(pid, name, max))
}

/// #2169: the pid of the first agent in the pane's process tree ([`lineage`] order, [`agentish`]),
/// when that one is Claude Code's by name ([`agentid::claude_cmd`]). So a codex that runs a
/// claude is no Claude pane, and a wrapper named after no agent is passed over.
fn tree_claude(pane_pid: &str, procs_t: &mut Option<Procs>) -> Option<String> {
    let first = lineage(pane_pid, procs_t).into_iter().find(|(_, c)| agentish(c))?;
    agentid::claude_cmd(&first.1).then_some(first.0)
}

/// #2290: the claude in the pane whose process is `pane_pid` ([`tree_claude`]), named as
/// `@cockpit_claude_pid` names one ([`agents::proc_mark`]). A wrapper that execs claude keeps
/// its pid, and the claude it became is the tree's first process. `None` when the pane's tree
/// holds no claude, or its start time cannot be read.
pub(crate) fn claude_proc(pane_pid: &str) -> Option<String> {
    agents::proc_mark(&agents::proc_root(), &tree_claude(pane_pid, &mut None)?)
}

/// #2838: what [`bg_tree`] finds among a pane's claude's children: no background command, `n` of
/// them still running, or why it cannot tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BgTree {
    /// none of its children leads its own session
    None,
    /// this many of its children lead their own session
    Running(usize),
    /// why its children cannot be read
    CannotTell(String),
}

/// #2838: whether the claude in the pane whose process is `pane_pid` still runs a background
/// command: a child of it that leads its own session (its stat's session, [`agents::stat_field`]
/// 3, is its own pid), as a shell Claude Code backgrounds or a command monitor does; its MCP
/// servers and helpers stay in its session. Only its children count, as a process one of those
/// starts in a session of its own (a browser an MCP server opens) is not Claude Code's background
/// command. A child that ended, gone from /proc ([`agents::proc_ended`]) or not yet reaped (state Z),
/// runs nothing. The claude is the one [`tree_claude`] finds in the pane's tree, read fresh, and
/// it must be the one `published` names, the pane's `@cockpit_claude_pid`
/// ([`agents::proc_mark`]): two claudes in one tree, or one its hooks did not name, cannot be told
/// about. The published pid is compared, never trusted on its own (AGENTS.md's rule), and nothing
/// is signalled. Two walks of /proc, the pane's tree and the claude's children, under
/// [`agents::proc_root`]: Linux's alone. A children list that cannot be read after a few tries,
/// or a child's stat that cannot be read for another cause than its end, is
/// [`BgTree::CannotTell`].
pub fn bg_tree(pane_pid: &str, published: &str) -> BgTree {
    let Some(claude) = tree_claude(pane_pid, &mut None) else {
        return BgTree::CannotTell("no claude was found in its process tree".into());
    };
    let root = agents::proc_root();
    if agents::proc_mark(&root, &claude).as_deref() != Some(published) {
        return BgTree::CannotTell("the claude in its process tree is not the one its hooks named".into());
    }
    bg_under(&root, &claude)
}

/// #2838: how many times [`bg_under`] reads a claude's children list before it cannot tell, as a
/// thread that ends during the read takes its children file with it.
const BG_READS: usize = 3;

/// #2838: [`bg_tree`]'s count of the children of process `claude`, read under `root`.
fn bg_under(root: &std::path::Path, claude: &str) -> BgTree {
    if !root.join("self/task").is_dir() {
        return BgTree::CannotTell("there is no /proc to read".into());
    }
    let Some(kids) = (0..BG_READS).find_map(|_| proc_children(root, claude)) else {
        return BgTree::CannotTell("the processes under its claude cannot be read".into());
    };
    let mut n = 0;
    for p in &kids {
        let stat = match std::fs::read_to_string(root.join(p).join("stat")) {
            Ok(s) => s,
            Err(e) if agents::proc_ended(&e) => continue,
            Err(_) => return BgTree::CannotTell(format!("the stat of process {p} under its claude cannot be read")),
        };
        match (agents::stat_field(&stat, 0), agents::stat_field(&stat, 3)) {
            (Some("Z"), _) => {}
            (_, Some(s)) if s == p => n += 1,
            (_, Some(_)) => {}
            (_, None) => return BgTree::CannotTell(format!("the stat of process {p} under its claude names no session")),
        }
    }
    if n == 0 { BgTree::None } else { BgTree::Running(n) }
}

/// #2169: what a resume of a claude found in the pane's tree goes without: the wrapper it runs
/// under, the pane's foreground job, which tmux names the pane by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrapper {
    /// The job's comm. For a script that is the script's file name, where tmux names the pane by
    /// its interpreter (`sh`).
    pub name: String,
    /// The names of the variables the claude has and the job does not ([`env_lost`]).
    pub env: Vec<String>,
}

/// The variables a resumed claude loses none of, so no note names them. A shell sets these in each
/// child's environment itself, so every shell wrapper would name them: bash's `_` and `SHLVL`,
/// and `PWD` and `OLDPWD`, which a `cd` sets (bash(1), "Shell Variables"); a resume starts in
/// the pane's saved folder, so no folder is lost with them. And `TERM`: tmux sets it in each new
/// pane from `default-terminal`, "the default value of the TERM environment variable" (tmux(1)),
/// so a resumed claude gets its own TERM.
const NOT_LOST: [&str; 5] = ["_", "SHLVL", "PWD", "OLDPWD", "TERM"];

/// [`Wrapper`] of the claude `claude` in the pane whose process is `pane_pid`: `None` when the
/// claude is the foreground job itself.
fn wrapper_of(pane_pid: &str, claude: &str) -> Option<Result<Wrapper, String>> {
    let Some(job) = fg_job(pane_pid) else {
        return Some(Err("no foreground job".into()));
    };
    (job != claude).then(|| {
        wrapper_by(
            proc_file(&job, "comm", 4096),
            proc_bytes(&job, "environ", CMDLINE_MAX),
            proc_bytes(claude, "environ", CMDLINE_MAX),
        )
    })
}

/// [`Wrapper`] off the job's comm, the job's environment and the claude's, or why it cannot be
/// read: a comm that is not there or empty, or an environment [`env_lost`] cannot read.
fn wrapper_by(comm: Option<String>, job_env: Option<Vec<u8>>, claude_env: Option<Vec<u8>>) -> Result<Wrapper, String> {
    let name = comm.map(|c| c.trim_end_matches('\n').to_string()).filter(|c| !c.is_empty());
    let name = name.ok_or("its name could not be read")?;
    Ok(Wrapper {
        name,
        env: env_lost(job_env, claude_env)?,
    })
}

/// #2512: the variables of the claude the pane's foreground `job` is that the pane's shell, its
/// process `pane_pid`, was not started with ([`env_lost`]). A restore starts the shell again
/// with tmux's environment and runs no alias, function or `env VAR=x`, so the claude loses them.
/// A claude that is the pane's own process is its own base, so it gives none.
fn shell_env_of(pane_pid: &str, job: Option<&str>) -> Result<Vec<String>, String> {
    let job = job.ok_or("no foreground job")?;
    env_lost(
        proc_bytes(pane_pid, "environ", CMDLINE_MAX),
        proc_bytes(job, "environ", CMDLINE_MAX),
    )
}

/// #2169, #2512: the names of the variables the claude's environment holds and `base`'s does
/// not, or holds with another value, sorted, without [`NOT_LOST`]; or why they cannot be read,
/// an environment that is not there or as long as the cap, which may be cut. Each environment is
/// the one its process was started with (`/proc/<pid>/environ`), so a variable that either
/// process changed later is not seen. Never a value: one can hold a token.
fn env_lost(base: Option<Vec<u8>>, claude: Option<Vec<u8>>) -> Result<Vec<String>, String> {
    let whole = |e: Option<Vec<u8>>| e.filter(|e| (e.len() as u64) < CMDLINE_MAX);
    let (Some(base), Some(claude)) = (whole(base), whole(claude)) else {
        return Err("its environment could not be read".into());
    };
    let had: HashSet<&[u8]> = base.split(|b| *b == 0).collect();
    let mut env: Vec<String> = claude
        .split(|b| *b == 0)
        .filter(|kv| !kv.is_empty() && !had.contains(kv))
        .filter_map(|kv| kv.split(|b| *b == b'=').next())
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .filter(|n| !NOT_LOST.contains(&n.as_str()))
        .collect();
    env.sort();
    env.dedup();
    Ok(env)
}

/// [`claude_argv_of`] a job whose `/proc` files `read` gives, by name and the most to read:
/// its cmdline, its comm, then its cmdline again.
fn claude_argv_by(mut read: impl FnMut(&str, u64) -> Option<String>) -> Option<Vec<String>> {
    let first = read("cmdline", CMDLINE_MAX)?;
    let comm = read("comm", 4096)?;
    let again = read("cmdline", CMDLINE_MAX)?;
    claude_argv_of(&first, &comm, &again)
}

/// The argv in `first`, a job's cmdline, when `comm`, read after it, is Claude Code's by the
/// shared rule ([`agentid::claude_cmd`], #1359), so never another agent's. `None` when `again`,
/// the cmdline read after `comm`, is not the same: the job ran another program in between, so the
/// argv and the name can be two programs'. `None` too for a cut argv, for an empty first word or
/// none, as a process that ended has an empty cmdline until it is reaped, and for a second word
/// that is there but empty: a title written over the argv leaves NULs after it, which read as
/// empty words. A claude started with an empty first argument reads the same. An empty word
/// later on is kept, as in `--tools ""`.
fn claude_argv_of(first: &str, comm: &str, again: &str) -> Option<Vec<String>> {
    let argv = argv_of(first);
    let whole = first == again && (first.len() as u64) < CMDLINE_MAX && !argv.first()?.is_empty();
    let titled = argv.get(1).is_some_and(String::is_empty);
    (whole && !titled && agentid::claude_cmd(comm.trim_end_matches('\n'))).then_some(argv)
}

/// #1750: how the Claude Code nearest above this process was started. A claude -p that a pane's
/// claude runs from its Bash tool inherits the pane's TMUX_PANE, so its hooks name that pane too,
/// and its session is not the pane's.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    /// No Claude Code above: a hook run by hand or by a test.
    NoClaude,
    /// One that no Claude Code started: the pane's own, started in its shell, also when it
    /// inherited [`CHILD_SESSION`] from a tmux server, a screen or a launcher that a tool started.
    Top,
    /// One that another Claude Code started from a tool: its own environment holds
    /// [`CHILD_SESSION`], and another claude is above it.
    Nested,
    /// The walk could not read a process on its way, and why.
    Unread(String),
}

/// What Claude Code sets "in subprocesses Claude Code spawns via the Bash, PowerShell, and Monitor
/// tools, hook commands, and status line commands", and IDE extensions do not, "so it reliably
/// distinguishes a nested session from a top-level claude launched in an IDE-integrated terminal"
/// (<https://code.claude.com/docs/en/env-vars>, "Variables", Claude Code 2.1.172 or later). A
/// hook's own environment always holds it, so [`launch`] reads the claude's. A claude can also
/// inherit it with no Claude Code above: "an inherited CLAUDE_CODE_CHILD_SESSION value, for example
/// from a screen session or a background launcher first started by Claude Code's Bash tool", and
/// "As of v2.1.178, Claude Code detects the tmux case automatically and ignores the inherited
/// marker" (the same page, CLAUDE_CODE_FORCE_SESSION_PERSISTENCE). So it counts only with a claude
/// above.
const CHILD_SESSION: &str = "CLAUDE_CODE_CHILD_SESSION=1";

/// [`Launch`] of the claude nearest above this process: its parents in /proc, the first whose
/// comm is Claude Code's ([`agentid::claude_cmd`]), that claude's own environment, and whether
/// another claude is above it.
pub(crate) fn launch() -> Launch {
    launch_by(&std::process::id().to_string(), |pid, name| proc_bytes(pid, name, CMDLINE_MAX))
}

/// Whether a hook, or a request from its pane's own process, may act on what [`launch`] found
/// (#1992): `Ok(true)` for a top claude or none above, `Ok(false)` for a nested claude, which acts
/// on nothing, and the walk's words for one that could not read a process. hook.rs's gate and the
/// state verb's requests (crate::panestate) both read it here.
pub(crate) fn acts(l: Launch) -> Result<bool, String> {
    match l {
        Launch::NoClaude | Launch::Top => Ok(true),
        Launch::Nested => Ok(false),
        Launch::Unread(why) => Err(why),
    }
}

/// [`launch`] over the /proc files `read` gives, by pid and name. A walk ends with no claude at
/// pid 0 or 1, and is bounded, since a parent chain read across a reused pid could loop. A stat,
/// comm or environment it cannot read on its way is an answer of its own, never "no claude". An
/// environment as long as the cap may be cut, so it counts as unread.
fn launch_by(me: &str, read: impl Fn(&str, &str) -> Option<Vec<u8>>) -> Launch {
    let parent = |pid: &str| -> Result<Option<String>, String> {
        let stat = read(pid, "stat").ok_or_else(|| format!("cannot read the parent of process {pid}"))?;
        let stat = String::from_utf8_lossy(&stat);
        let p = agents::stat_field(&stat, 1)
            .filter(|p| agents::all_digits(p))
            .ok_or_else(|| format!("cannot read the parent of process {pid}"))?;
        Ok((p != "0" && p != "1").then(|| p.to_string()))
    };
    let claude = |pid: &str| -> Result<bool, String> {
        let c = read(pid, "comm").ok_or_else(|| format!("cannot read the name of process {pid}"))?;
        Ok(agentid::claude_cmd(String::from_utf8_lossy(&c).trim_end_matches('\n')))
    };
    let above = |from: &str| -> Result<Option<String>, String> {
        let mut pid = from.to_string();
        for _ in 0..64 {
            let Some(p) = parent(&pid)? else {
                return Ok(None);
            };
            if claude(&p)? {
                return Ok(Some(p));
            }
            pid = p;
        }
        Ok(None)
    };
    let walk = || -> Result<Launch, String> {
        let Some(c) = above(me)? else {
            return Ok(Launch::NoClaude);
        };
        let env = read(&c, "environ")
            .filter(|e| (e.len() as u64) < CMDLINE_MAX)
            .ok_or_else(|| format!("cannot read the environment of claude {c}"))?;
        if !env.split(|&b| b == 0).any(|v| v == CHILD_SESSION.as_bytes()) {
            return Ok(Launch::Top);
        }
        Ok(if above(&c)?.is_some() { Launch::Nested } else { Launch::Top })
    };
    walk().unwrap_or_else(Launch::Unread)
}

/// One pane as the branch popup's goto reads it (#303, #470).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneDir {
    pub id: String,
    /// The board's agent test ([`row_pane`]): @panestate, a command the agent glob or the version
    /// shape names, or an agent in the pane's process tree (#2159)
    pub agent: bool,
    pub dir: String,
    /// @cockpit_session as the pane holds it, empty when unset (#1575)
    pub session: String,
    /// How a message names the pane ([`row_label`], #2683), `None` while the agent list is unread
    pub label: Option<Label>,
}

/// Every pane's work dir off the one pane listing ([`pane_listing`]), as `scripts/lib/workdir.sh`
/// gave it to goto. The agent test is the board's ([`row_pane`]), the process tree included, and
/// the rows share one [`Procs`], so it forks at most one `ps` for the list (#2159). Each row's
/// folder is the one rule's ([`pane_dir`]). Cockpit's own popups are no panes (#1248). Each
/// carries the session its pane publishes (#1575) and its label ([`row_label`], #2683).
/// `Err` says why there is no list ([`listing_why`], #2718): a row tmux's time limit cut would
/// leave its pane out.
pub fn pane_dirs() -> Result<Vec<PaneDir>, String> {
    let _pass = ReadPass::begin();
    let rows = pane_listing("pane dirs", FIELDS, SEP).map_err(listing_why)?;
    let roots = transcript::roots(&accounts::listed());
    let (mut procs_t, mut skipped, mut dirs) = (None, 0, vec![]);
    for f in rows.iter().map(|l| l.split(SEP).collect::<Vec<_>>()) {
        match pane_dir(&f, &roots, &mut procs_t) {
            Some(d) => dirs.push(d),
            // a whole row pane_dir refuses holds no pane id (#2544)
            None if f.len() >= FIELDS_N => skipped += 1,
            None => {}
        }
    }
    skipped_rows("workdir list-panes", skipped);
    Ok(dirs)
}

/// One row's [`PaneDir`], by the board's agent test ([`row_pane`]), whose walk of a tree reads
/// `procs_t` ([`lineage`]). Its folder is the one rule's (#2467), as [`workdir_read`] takes it: an
/// agent's by [`agent_work`], its transcript found under `roots`, any other pane's, or an agent's
/// whose folder is not on disk, by [`plain_work`], which never reads @cockpit_cwd.
fn pane_dir(f: &[&str], roots: &[std::path::PathBuf], procs_t: &mut Option<Procs>) -> Option<PaneDir> {
    if f.len() < FIELDS_N || !crate::board::is_pane_id(f[Field::Id.i()]) {
        return None;
    }
    let pane = row_pane(f, procs_t, false).map(|(p, _)| p);
    let agent = pane.is_some();
    let label = row_label(f, pane.as_ref(), agents_read()).ok();
    let dir = pane
        .and_then(|p| agent_work(p, f, roots))
        .map_or_else(|| plain_work(f[Field::Dir.i()], f[Field::Path.i()]), |(w, _)| w)
        .dir;
    Some(PaneDir {
        id: f[Field::Id.i()].to_string(),
        agent,
        dir,
        session: unsentinel(f[Field::Sess.i()]),
        label,
    })
}

/// #2118: `cockpit-tui workdir --set`'s write. `dir`, which the caller took by the writers' folder
/// rule ([`workdir::settable`]), becomes `pane`'s @cockpit_dir, and in the same tmux call
/// @cockpit_folder becomes the name ([`folder_of`]) of the folder the board then picks:
/// [`pane_dir`]'s answer on the pane's FIELDS row, read once, with `dir` in place of @cockpit_dir
/// (Field::Dir). So a folder set by hand reaches the tab, the border and the board at once. `Err`
/// says why nothing was set: tmux failed the read, answered with a row that is not the pane's own
/// ([`pane_answer`], as [`one_row`] tests its read; a pane that is not there answers an empty one),
/// gave no whole row, or refused the write ([`tmux_write_said`], `COCKPIT_READONLY` among its
/// reasons), each [`WriteError::Refused`]. A write tmux did not answer may still land
/// ([`WriteError::Late`], #2695). One [`ReadPass`], so the row's agent test and its label take one
/// answer, or one no answer, from at most one read of the agent list (#2683). Each set goes twice
/// with -q ([`twice_q`], #2774): a cut option name drops one copy and the other lands, where a plain
/// set's failure dropped @cockpit_folder after it and left the old folder's name. The -q also hides
/// a pane gone between the read and the write, which has no folder left to name, so the write reads
/// nothing back.
pub(crate) fn set_workdir(pane: &str, dir: &str) -> Result<(), WriteError> {
    let _pass = ReadPass::begin();
    let out = tmux_said(&["display-message", "-p", "-t", pane, FIELDS]).map_err(|e| WriteError::Refused(e.to_string()))?;
    pane_answer(pane, &out).ok_or_else(|| WriteError::Refused(no_pane(pane)))?;
    let mut f: Vec<&str> = out.trim_end_matches('\n').split(SEP).collect();
    if let Some(d) = f.get_mut(Field::Dir.i()) {
        *d = dir;
    }
    let w = pane_dir(&f, &transcript::roots(&accounts::listed()), &mut None)
        .ok_or_else(|| WriteError::Refused(format!("tmux gave no whole row for {pane}")))?;
    let (dir, name) = (crate::branch::semi_esc(dir.to_string()), crate::branch::semi_esc(folder_of(&w.dir)));
    tmux_write_said(&twice_q(
        pane,
        &[("@cockpit_dir", Some(dir.as_str())), ("@cockpit_folder", Some(name.as_str()))],
    ))
    .map(drop)
}

/// #519: the board's agent test for one pane (`row_pane`: @panestate, an agentish
/// command, a version-shaped name, the process tree), so the info screen cannot
/// decide differently from the board which panes have a transcript to read.
pub fn is_agent(pane: &str) -> bool {
    one_row(pane).is_some()
}

/// The value in `said`, tmux's answer to a `display-message -p -t <pane>` format that starts
/// `#{pane_id}`, when `pane` answered for itself: what follows its first `\037`, empty when there
/// is none. `None` when another pane or none answered: tmux takes `-t` quietly there, so a pane
/// that is not there answers an empty line and exit 0, not an error. The reads that test the
/// answer's own id call it (#1769), `cockpit-panel` asks through `cockpit-tui label`, and
/// lib/workdir.sh through `cockpit-tui workdir` (#2467). The info screen tests only that the id is
/// not empty (#2126).
pub(crate) fn pane_answer(pane: &str, said: &str) -> Option<String> {
    let said = said.strip_suffix('\n').unwrap_or(said);
    let (id, rest) = said.split_once(SEP).unwrap_or((said, ""));
    (id == pane).then(|| rest.to_string())
}

/// What is said of `pane` when tmux's answer for it, whole, has another pane id ([`pane_answer`]):
/// the empty one a format prints for a pane that is gone.
pub(crate) fn no_pane(pane: &str) -> String {
    format!("tmux has no pane {pane}")
}

/// One pane's FIELDS row, read with one `display-message`, through the fetch's
/// `row_pane`, in a [`ReadPass`], its own or the one its caller holds (#2518): its Pane and the
/// fields, or `None` when it is not there, is not an agent's, or tmux did not answer ([`pane_row`]).
fn one_row(pane: &str) -> Option<(Pane, Vec<String>)> {
    pane_row(pane).ok().flatten()
}

/// [`pane_work`]'s and the info screen's refusal when tmux did not answer the read of the pane's
/// FIELDS row, or gave one short of FIELDS (#2467), as `workdir` refuses it (exit 3).
pub const ROW_UNREAD: &str = "tmux did not answer the read of the pane";

/// [`one_row`]'s read, which tells a read tmux did not answer, or a row short of FIELDS (#1374),
/// the `Err` [`ROW_UNREAD`], from a pane that is not there or is not an agent's, `Ok(None)`.
fn pane_row(pane: &str) -> Result<Option<(Pane, Vec<String>)>, &'static str> {
    // a pass of its own, or the caller's: the agent test asks for the agent list once for the
    // row, and once for each process of its tree, so an unanswered list would cost a call at
    // each (#2371)
    let _pass = ReadPass::begin();
    let out = tmux(&["display-message", "-p", "-t", pane, FIELDS]).ok_or(ROW_UNREAD)?;
    // A missing pane exits 0 with every field empty: [`pane_answer`] is the test, before the
    // agent test can fork `ps` for a pid that is not there.
    if pane_answer(pane, &out).is_none() {
        return Ok(None);
    }
    let f: Vec<&str> = out.trim_end_matches('\n').split(SEP).collect();
    if f.len() < FIELDS_N {
        return Err(ROW_UNREAD);
    }
    // of the callers only `accounts switch` reads `ended`, through `Pane::subs_running` (#1984),
    // and a pane it moves runs claude, so it has not ended
    Ok(row_pane(&f, &mut None, false).map(|(p, _)| (p, f.iter().map(|s| s.to_string()).collect())))
}

/// #1603: one pane's account by its id, off [`one_row`]'s read. One account is named too, unlike on
/// a tile: the accounts picker shows its reading (#1814). Unlike [`agent_at`], the switch's read,
/// it reads no subagent (#1984): a caller would pay for a folder it does not use. #2673: with the
/// pane's `@cockpit_bill` (Field::Bill) from the same read, as auto mode decides on both. `None`
/// for a pane that is not there or not an agent's, or one the rule names no account for.
pub fn account_bill_at(pane: &str) -> Option<(String, String)> {
    let (_, f) = one_row(pane)?;
    let f: Vec<&str> = f.iter().map(String::as_str).collect();
    Some((account_of(&f, &accounts::listed())?, unsentinel(f[Field::Bill.i()])))
}

/// #1817: the pane's account off [`one_row`]'s read, as [`account_bill_at`] names it, for
/// `acct-note`, which files the status line's reading under the pane's account, and `None` for a
/// pane with a bill (@cockpit_bill, Field::Bill). No run has shown whose allowance the status line
/// reports once the account mod sends the pane's model requests on another account's token, so it
/// files none rather than one under the wrong account.
pub fn note_account_at(pane: &str) -> Option<String> {
    let (_, f) = one_row(pane)?;
    let f: Vec<&str> = f.iter().map(String::as_str).collect();
    unsentinel(f[Field::Bill.i()])
        .is_empty()
        .then(|| account_of(&f, &accounts::listed()))
        .flatten()
}

/// #1604: the pane options the hooks write about the claude a pane runs, which a restart of the
/// pane ends: its state with the text, ask, wait and allowance that go with it and its context
/// fill, the config dir its hooks saw and their mark that they saw none, its session's id,
/// transcript and start folder, its subagent count, its foreground and agent-view marks, the review
/// marks of its Stop, and the session's name its status line wrote (`@cockpit_title`, #2091), which
/// the tile shows in place of the folder's name, and the account mod's bill, its token file, its
/// mark and what it said (#1817), which are [`BILL`], the claude process its SessionStart
/// named (#2290), the mod's draft mark ([`DRAFT`], #2673), and the held count and ids a held Stop
/// wrote ([`HELD`], #1561, #1565): the tasks that held the pane end with the claude, and auto
/// mode's spent mark ([`SPENT`], #2673). The folder
/// the pane works in, `@cockpit_dir`, `@cockpit_cwd`, `@cockpit_folder` and
/// `@cockpit_dir_before`, is not here: it outlives the claude, and the new one starts in it. Nor are the poller's job binding, which is
/// not about the pane's own claude, and the names and baskets a person or the plugin set.
pub(crate) const CLAUDE_RECORD: [&str; HOOKS_RECORD.len() + HELD.len() + 1 + MOD_RECORD.len()] = joined(
    &joined::<{ HOOKS_RECORD.len() + HELD.len() + 1 }>(&joined::<{ HOOKS_RECORD.len() + HELD.len() }>(HOOKS_RECORD, &HELD), &[SPENT]),
    &MOD_RECORD,
);

/// #2673: the spent mark auto mode leaves on a pane whose restart its draft gate left (`fleet`'s
/// `auto_pane`), as unsent or queued text may be lost, or its hold for a background command its
/// claude may still run (#2838), `<end> <pid>:<start>`: the end of the account's closed window as a
/// unix second, and the claude the draft mark was read for, or the one `@cockpit_claude_pid` names.
/// The board shows it only for that claude and before that end (Field::Spent, [`spent_live`]), and
/// only on a claude `m` is offered on (`board::switchable`).
/// Auto mode's next run on the pane unsets it, and so do a move through the account mod and a
/// restart's forget ([`CLAUDE_RECORD`]). A claude that ends, or another that starts, unsets or
/// changes `@cockpit_claude_pid`, which the board compares, so the mark shows nothing then.
pub(crate) const SPENT: &str = "@cockpit_spent";

/// #2673: the spent mark names the pane's own claude, as a tmux format: the board's read of it
/// ([`FIELDS`]) and the draft mark's retry (`panestate::Req::Retry`) test it.
pub(crate) const SPENT_MINE: &str = spent_mine!();

/// The options a held Stop writes for its held tasks: the count, `@cockpit_bg` (#1561), and the
/// ids, `@cockpit_bg_ids` (#1565). The one list of them. Every clear of the count clears the ids,
/// through this list: `panestate`'s unset inside a guarded body, its clear ahead of a prompt's
/// guard and its counts with nothing held, and a restart's forget ([`CLAUDE_RECORD`]). A turn
/// under way with no prompt clears the ids alone (`panestate`).
pub(crate) const HELD: [&str; 2] = ["@cockpit_bg", "@cockpit_bg_ids"];

/// #2673: what the account mod writes about the claude it runs in: [`BILL`] and [`DRAFT`]. A
/// restart forgets them ([`CLAUDE_RECORD`]) and so does a SessionEnd but a clear's or a resume's
/// (`panestate`, End::Keep). A SessionStart
/// of another claude drops [`BILL`] alone: the new claude's mod writes its draft mark at its own
/// start, and a drop at the hook's SessionStart could come after it.
pub(crate) const MOD_RECORD: [&str; BILL.len() + 1] = joined(&BILL, &[DRAFT]);

/// #2673: the account mod's draft mark (mods/cockpit-events/hooks/draft.js): `1 <pid>:<start>`
/// while the pane holds text of the person's that a restart would lose, typed in the prompt box or
/// queued behind a turn (#2806), `0 <pid>:<start>` while it holds none, each naming the claude the
/// mod runs in as [`@cockpit_claude_pid`](CLAUDE_RECORD) does. The mod writes it
/// through agent-state's `account-mod <pane> draft`, whose launch gate lets no nested claude
/// write it (#2797).
/// Unset is a pane whose claude has no mod writing it, so nobody can tell whether it holds unsent
/// or queued text. Auto mode restarts a pane only while it reads `0` for the claude the pane runs
/// ([`when_no_draft`]), and so does a hand restart with no yes to that text. [`draft_of`] reads it.
pub(crate) const DRAFT: &str = "@cockpit_draft";

/// #2671: the mark `cockpit-tui resume restart` sets on the pane after its respawn, in the same
/// tmux call: the new process's `#{pane_pid}` (`resume::restart`). The session plugin's read
/// (`hook::session::READ`, which spells the name) says yes only while it equals the pane's
/// `#{pane_pid}`, so it holds for that one process: a mark left on an older process, or by a resume
/// that never started, says no to the next. It tells the new claude's start note, and any
/// SessionStart unsets it (`hook::session::calls`). Not in [`CLAUDE_RECORD`]: it is for
/// the claude that starts, not the one before.
pub(crate) const RESTARTED: &str = "@cockpit_restarted";

/// #2673: what a pane's draft mark ([`DRAFT`]) says of unsent or queued text in the claude the
/// pane runs: a prompt in its box, or one sent over a running turn (#2806).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draft {
    /// `0` for the pane's claude: no unsent or queued text
    Empty,
    /// `1`: unsent or queued text
    Typed,
    /// unset, as from a claude without the account mod, or a value that is neither `0` nor `1`
    /// and a claude: nobody can tell
    Unknown,
    /// `0` for another claude than the one the pane runs, one its claude outlived
    Other,
}

/// #2673: [`Draft`] of the draft mark `mark` on a pane whose `@cockpit_claude_pid` is `claude`.
/// The one reading of the mark in Rust. [`when_no_draft`] is the same rule as a tmux format, as
/// it is read in the restart's own call: its test passes only for [`Draft::Empty`].
pub fn draft_of(mark: &str, claude: &str) -> Draft {
    match mark.split_once(' ') {
        Some(("1", _)) => Draft::Typed,
        Some(("0", c)) if c == claude && !c.is_empty() => Draft::Empty,
        Some(("0", _)) => Draft::Other,
        _ => Draft::Unknown,
    }
}

/// #2290: the account mod's bill, its token file, its mark and what it said (#1817), which go with
/// the claude they were written for. A restart forgets them ([`CLAUDE_RECORD`]), a SessionEnd
/// does (`panestate`), and a SessionStart of another claude process does
/// (`hook::session::calls`). The one list of them.
pub(crate) const BILL: [&str; 4] = ["@cockpit_bill", "@cockpit_bill_file", BILL_MOD, "@cockpit_bill_said"];

/// #2331, #2646: the account mod's mark, one of [`BILL`]: `loaded <pid>:<start>`
/// ([`loaded_claude`]) or `held`. A SessionStart keeps a loaded mark that names the claude it
/// starts (`hook::session::calls`).
pub(crate) const BILL_MOD: &str = "@cockpit_bill_mod";

/// #2290, #2646: the claude a loaded mark names, the `<pid>:<start>` after `loaded `, or `None` for
/// any other mark. The one reader of that shape, for the switch and a SessionStart.
pub(crate) fn loaded_claude(mark: &str) -> Option<&str> {
    mark.strip_prefix("loaded ")
}

/// [`CLAUDE_RECORD`] but [`HELD`] and [`MOD_RECORD`].
const HOOKS_RECORD: &[&str] = &[
    "@panestate",
    "@panestate_msg",
    "@panestate_ask",
    "@panestate_since",
    "@panestate_rl",
    "@panestate_ctx",
    "@cockpit_cfg",
    "@cockpit_cfg_unseen",
    "@cockpit_session",
    "@cockpit_transcript",
    "@cockpit_resume_dir",
    "@cockpit_subs",
    "@cockpit_fg",
    "@cockpit_agentview",
    "@cockpit_review",
    "@cockpit_review_queued",
    "@cockpit_review_err",
    "@cockpit_title",
    "@cockpit_claude_pid",
];

/// `a` then `b`, as one array of `N` names, `N` their two lengths summed, for a `const`.
const fn joined<const N: usize>(a: &[&'static str], b: &[&'static str]) -> [&'static str; N] {
    let mut out = [""; N];
    let mut i = 0;
    while i < a.len() {
        out[i] = a[i];
        i += 1;
    }
    let mut j = 0;
    while j < b.len() {
        out[i + j] = b[j];
        j += 1;
    }
    out
}

/// #1604: tmux's arguments that unset each of [`CLAUDE_RECORD`] on `pane`, each command after a
/// `;`, for `accounts switch` to put after its `respawn-pane` in the same call. tmux stops a
/// command list at a command that fails, so a respawn it refuses leaves the running claude's record
/// whole. The one list of what a pane forgets of the claude a restart ends.
pub(crate) fn forget_claude(pane: &str) -> Vec<String> {
    CLAUDE_RECORD
        .iter()
        .flat_map(|&o| [";", "set-option", "-pqu", "-t", pane, o])
        .map(String::from)
        .collect()
}

/// #2673: one tmux call that runs `args` on `pane` only while its [`DRAFT`] reads `0` for the claude
/// the pane runs, its `@cockpit_claude_pid`, and its `@panestate` reads `state`, all read in the
/// same call. With `state` `None`, for auto mode and a hand restart without a yes to the
/// background, the turn is over: `done` or `error`. A hand restart with a yes to the background
/// passes the `@panestate` the switch read before its login check, as a person may restart a
/// claude with no state from its hooks, or one whose turn Esc cut, which tmux still holds
/// `running`; a turn that starts since then moves it off that value, but for a cut turn's
/// `running`, which a new prompt keeps. Only a state the hooks write goes into the format,
/// `State`'s words or `""` for unset (`#{==:#{@panestate},}`, which an option set to `""` by hand,
/// as no hook does, reads the same), so a `,`, `}` or `#` set by hand cannot change the test:
/// `None` back for any other. A `0` of a claude that ended with no SessionEnd, or of
/// a mod since turned off, names a claude the pane no longer runs, and a prompt sent since the
/// switch read the pane has made it `running`. The test is an `if-shell -F` that picks its `1`
/// after every compare, so a test tmux's format time limit cuts reads "" and runs nothing, as an
/// unset or `1` mark does, and one with no `@cockpit_claude_pid` does too. This test is the one
/// place that decides whether a pane with no mark restarts (#2673: the owner's call). Its other
/// branch prints [`LEFT`], which the caller reads in tmux's answer. `args` stand as tmux would
/// read them as its own arguments: a lone `;` ends a command, and one that ends in `\;`
/// ([`crate::branch::semi_esc`]) holds a `;` there. In the branch, which tmux parses as one
/// command string and expands no format in, a `;` stays bare and every other argument goes in
/// single quotes, each `'` in it as `'\''`. A key pressed after this call's test and before its
/// respawn is not seen: the mark's write is one call of the mod's after the key.
pub(crate) fn when_no_draft(pane: &str, args: &[String], state: Option<&str>) -> Option<Vec<String>> {
    let word = |a: &str| {
        let a = a.strip_suffix("\\;").map_or_else(|| a.to_string(), |s| format!("{s};"));
        format!("'{}'", a.replace('\'', "'\\''"))
    };
    let body: Vec<String> = args.iter().map(|a| if a == ";" { a.clone() } else { word(a) }).collect();
    let mine = format!("#{{&&:#{{@cockpit_claude_pid}},#{{==:#{{{DRAFT}}},0 #{{@cockpit_claude_pid}}}}}}");
    let over = match state {
        None => crate::panestate::TURN_OVER.to_string(),
        Some(s) if State::from(s).as_str() == s => format!("#{{==:#{{@panestate}},{s}}}"),
        Some(_) => return None,
    };
    let test = format!("#{{?#{{&&:{mine},{over}}},1,0}}");
    // -l prints the word as it is, never read as a format
    let left = format!("display-message -p -l {LEFT}");
    Some(
        ["if-shell", "-F", "-t", pane, test.as_str(), body.join(" ").as_str(), left.as_str()]
            .map(String::from)
            .to_vec(),
    )
}

/// #2673: what [`when_no_draft`]'s other branch prints: the pane's draft mark did not read `0`.
pub(crate) const LEFT: &str = "cockpit-draft-left";

/// `accounts switch`'s read of one pane (#1725): its agent off [`one_row`], with the subagents
/// the fetch fills ([`fill_subs`], #1984) under `listed`'s transcript roots, a running turn Esc
/// cut read as the fetch reads it ([`esc_cut`], #2671), and the account
/// [`account_of`] names for it in `listed`, then its login account ([`login_of`], #1817). `None` for
/// a pane that is not there or not an agent's. Known gap, `esc_cut`'s own: between Enter and
/// Claude Code writing the prompt row, a claude that has started a new turn after an interrupt
/// still reads as no state, so a yes given in that gap lets the last look pass and the restart cut
/// the new prompt off. The gap lasts until Claude Code writes the row.
pub(crate) fn agent_at(pane: &str, listed: &[(String, std::path::PathBuf)]) -> Option<(Pane, Option<String>, Option<String>)> {
    let (p, f) = agent_row(pane, listed)?;
    let f: Vec<&str> = f.iter().map(String::as_str).collect();
    Some((p, account_of(&f, listed), login_of(&f, listed)))
}

/// [`agent_at`]'s agent and the FIELDS row it was read off ([`one_row`]): its subagents filled
/// under `listed`'s transcript roots ([`fill_subs`]), and a running turn Esc cut read as no state
/// ([`esc_cut`]).
fn agent_row(pane: &str, listed: &[(String, std::path::PathBuf)]) -> Option<(Pane, Vec<String>)> {
    let (mut p, row) = one_row(pane)?;
    let f: Vec<&str> = row.iter().map(String::as_str).collect();
    let roots = transcript::roots(listed);
    fill_subs(&mut p, &f, &roots, true);
    let (sess, path) = (p.sess.clone(), p.path.clone());
    esc_cut(&mut p, || {
        transcript::locate(&roots, f[Field::Transcript.i()], &sess, &path).is_some_and(|t| read_facts(&t.to_string_lossy()).interrupted)
    });
    Some((p, row))
}

/// #2671: what `cockpit-tui resume restart` reads of a pane, all off one read of its FIELDS row
/// ([`agent_row`]), so each part is of the same claude.
pub(crate) struct Restarting {
    /// its agent, as [`agent_at`] reads it: the one idle rule's input ([`Pane::busy`])
    pub(crate) pane: Pane,
    /// what a layout save records of it off the same row ([`layout_pane`]): the config dir, the
    /// start folder and the argv a resume passes again. `None` for a row a save leaves out.
    pub(crate) layout: Option<LayoutPane>,
    /// the account mod's bill, `@cockpit_bill` (Field::Bill), empty when unset
    pub(crate) bill: String,
    /// the account [`account_of`] names for it, as [`agent_at`] does, for the last look's
    /// [`Seen::Account`]
    pub(crate) on: Option<String>,
}

/// #2671: [`Restarting`] for pane `pane`, with `listed` the accounts, as [`agent_at`] takes
/// them. `None` for a pane that is not there or not an agent's.
pub(crate) fn restart_read(pane: &str, listed: &[(String, std::path::PathBuf)]) -> Option<Restarting> {
    let (p, row) = agent_row(pane, listed)?;
    let f: Vec<&str> = row.iter().map(String::as_str).collect();
    Some(Restarting {
        layout: layout_pane(&f, &mut None),
        bill: unsentinel(f[Field::Bill.i()]),
        on: account_of(&f, listed),
        pane: p,
    })
}

/// #2696: what a switch saw of a pane when it read it first, for [`unchanged`] to look at again
/// right before the switch writes: the switch can wait on claude in between (its login check), and
/// a prompt sent then, or another run's restart, must not be cut by its write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seen {
    /// Its claude's turn was over for `by` ([`Pane::busy`], #2671), the one idle rule: free, or
    /// with `free` false a doubt the switch went past, and the second read lets no doubt in that
    /// the first did not see.
    Idle { by: Asker, free: bool },
    /// Its claude, as [`claude_id`] names it: the caller's own first read, or the board's at the
    /// key press (`resume restart --seen`, #2671).
    Claude(String),
    /// The account [`account_of`] named for it, `None` for no account.
    Account(Option<String>),
    /// #2695: the account the board's tile showed when `m` was pressed (`accounts switch
    /// --seen`): the person's view, not the switch's, and its words say so.
    Pressed(String),
}

/// #2696: the claude `p` runs, for [`Seen::Claude`]: the pane's process and its session id,
/// `<pid>/<session>`. A restart (`respawn-pane -k`) gives the pane a new process and unsets the
/// session, and the new claude's hooks write another. Not the claude's own pid and start time
/// ([`claude_proc`]): that reads `/proc` for a claude in the pane's tree, and a pane whose
/// claude cannot be found there would have no name to compare.
pub(crate) fn claude_id(p: &Pane) -> String {
    claude_id_of(&p.pid, &p.sess)
}

/// #2875: [`claude_id`] of pane process `pid` and session `sess`, as one read of the pane gives them
/// without a whole row: the one place that spells the id.
pub(crate) fn claude_id_of(pid: &str, sess: &str) -> String {
    format!("{pid}/{sess}")
}

/// #2875: whether the claude in the tree of pane process `pane_pid`, as [`claude_proc`] reads it
/// from `/proc` (its pid and start time), is `named`, the claude its hooks named in
/// `@cockpit_claude_pid`: the one test of a pane running the claude its hooks named, for
/// `resume restart` and the panel's send. `None` when its claude process cannot be read.
pub(crate) fn runs_named(pane_pid: &str, named: &str) -> Option<bool> {
    claude_proc(pane_pid).map(|now| now == named)
}

/// #2875: whether claude process `pid` is in front of its terminal: its process group is the
/// terminal's foreground group, read off its stat as [`fg_job`] reads a pane's. Not so for a
/// claude stopped with ^Z or put in the background with a shell in front, nor for one that opened
/// a program of its own there, as an editor: text pasted then would go to that program.
/// `None` when its stat cannot be read.
pub(crate) fn in_front(pid: &str) -> Option<bool> {
    let stat = proc_file(pid, "stat", 4096)?;
    Some(agents::stat_field(&stat, 2)? == agents::stat_field(&stat, 5)?)
}

/// #2671: what reads a pane again right before it writes ([`unchanged`]), for the words of its
/// refusal: `accounts switch` or `resume restart`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Switch,
    Restart,
}

impl Act {
    /// What read the pane first, and what was not done.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Act::Switch => ("the switch", "its account was not switched"),
            Act::Restart => ("the restart", "it was not restarted"),
        }
    }
}

/// #2696: `Ok` when pane `pane` still is as each of `seen` says, by one fresh read of it
/// ([`agent_at`]), in `seen`'s order. Else why, the first that differs, in words that end
/// `nothing changed`, as the caller then writes nothing: the pane is gone or runs no claude, its
/// turn is not over for the asker ([`Pane::busy`], the one idle rule the first read took too: it
/// started working, or its background subagents run or cannot be read), it runs another claude, or
/// it is on another account. An accounts list that cannot be read is its own reason. A pane on
/// another account carries the pool's note ([`accounts::Found::with_pool_note`], #2714), as one
/// billed to an account only the pool lets in reads as on no account when the pool cannot be read.
/// #2671: `act` names who read it first, and what it did not do, in each refusal.
pub(crate) fn unchanged(pane: &str, act: Act, seen: &[Seen]) -> Result<(), String> {
    let (reader, undone) = act.words();
    let found = accounts::read()?;
    let Some((p, on, _)) = agent_at(pane, &found.accounts).filter(|(p, _, _)| agentid::is_claude(&p.cmd, true)) else {
        return Err(format!("{pane} is gone or runs no claude now: nothing changed"));
    };
    let unread = subagents::take_unread();
    for s in seen {
        match s {
            Seen::Idle { by, free } => {
                if let Some(why) = &unread {
                    return Err(format!(
                        "{pane}'s background subagents cannot be read now ({why}), so {undone}: nothing changed"
                    ));
                }
                let now = match p.busy(*by) {
                    Verdict::Busy(busy) => Some(busy.now(p.state)),
                    Verdict::Ask(doubt) if *free => Some(doubt.now().to_string()),
                    _ => None,
                };
                if let Some(now) = now {
                    return Err(format!(
                        "{pane} started working ({now}) after {reader} read it, so {undone}: nothing changed"
                    ));
                }
            }
            Seen::Claude(id) if claude_id(&p) != *id => {
                return Err(format!("{pane} runs another claude than when it was read: nothing changed"));
            }
            Seen::Account(a) if on != *a => {
                let now = on.as_deref().unwrap_or("no account");
                let was = a.as_deref().unwrap_or("no account");
                return Err(found.with_pool_note(format!("{pane} is on {now}, not {was} as when {reader} read it: nothing changed")));
            }
            Seen::Pressed(a) if on.as_deref() != Some(a.as_str()) => {
                let now = on.as_deref().unwrap_or("no account");
                return Err(found.with_pool_note(format!("{pane} is on {now}, not {a} as when you pressed it: nothing changed")));
            }
            Seen::Claude(_) | Seen::Account(_) | Seen::Pressed(_) => {}
        }
    }
    Ok(())
}

/// #1815: the agent panes the board names account `name` for ([`account_of`]) and whose agent
/// runs, not ended, by its own read and agent test ([`row_pane`]), off the one pane listing
/// ([`pane_listing`]). A claude started outside tmux, or one whose hooks have not run or saw no
/// dir, is no such pane. `Err` when the board cannot name panes for the account: tmux gives no
/// list, or cut it at each read ([`listing_why`], #2718), the agent list is unread
/// ([`agents_read`]) or empty ([`agents_named`], #2056), the accounts cannot be read
/// ([`accounts::read`]), or `name` is not among them.
pub(crate) fn agents_on(name: &str) -> Result<Vec<String>, String> {
    let rows = pane_listing("account panes", FIELDS, SEP).map_err(|e| match e {
        Reread::Tmux(e) => format!("tmux gave no list of panes: {e}"),
        e => listing_why(e),
    })?;
    agents_read()?;
    agents_named()?;
    let found = accounts::read()?;
    let listed = &found.accounts;
    if !listed.iter().any(|(n, _)| n == name) {
        return Err(found.with_pool_note(format!(
            "account {name} is not listed (cockpit-tui accounts says why), so no pane is named for it"
        )));
    }
    let (mut procs_t, mut skipped) = (None, 0);
    let on: Vec<String> = rows
        .iter()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(SEP).collect();
            // #2544: a whole row whose pane or window id breaks its rule names no pane: dropped and counted
            if f.len() >= FIELDS_N && !row_ids_ok(&f) {
                skipped += 1;
                return None;
            }
            let (p, _) = row_pane(&f, &mut procs_t, true)?;
            (!p.ended && account_of(&f, listed).as_deref() == Some(name)).then_some(p.id)
        })
        .collect();
    skipped_rows("accounts list-panes", skipped);
    Ok(on)
}

/// A name the board shows, an agent's as Field::AgentName holds it or a folder's as the session
/// hook publishes it: untrusted, so cleaned.
fn name_of(raw: &str) -> String {
    crate::pick::clean(raw).trim().to_string()
}

/// Why [`label_of`] gives no label. `cockpit-tui label` exits 1 for the first and 3 for the second.
#[derive(Debug, PartialEq, Eq)]
pub enum NoLabel {
    /// tmux has no such pane, or is not reachable
    Gone,
    /// The pane answered, but tmux did not answer the read of the agent list ([`agents_read`]).
    /// The agent test needs the list, so this says nothing about the pane.
    ListUnread,
}

/// [`Pane::full_label`] of any pane by its id, off one FIELDS read (#1407). An agent's, by the
/// board's own test ([`row_pane`]), carries its name; any other is named by its window (#2116).
/// [`NoLabel::ListUnread`] rather than a label while the agent list is unread: without it the
/// window would stand in for an agent's name. One [`ReadPass`], so the row's agent test and the
/// list's read take one answer, or one no answer, from at most one call (#2683).
pub fn label_of(pane: &str) -> Result<Label, NoLabel> {
    let _pass = ReadPass::begin();
    let out = tmux(&["display-message", "-p", "-t", pane, FIELDS]).ok_or(NoLabel::Gone)?;
    let f: Vec<&str> = out.trim_end_matches('\n').split(SEP).collect();
    // a missing pane exits 0 with every field empty, as for one_row
    if f.len() < FIELDS_N || pane_answer(pane, &out).is_none() {
        return Err(NoLabel::Gone);
    }
    let pane = row_pane(&f, &mut None, false).map(|(p, _)| p);
    row_label(&f, pane.as_ref(), agents_read())
}

/// [`Pane::full_label`] of one FIELDS row, `pane` the row's [`row_pane`] verdict: an agent's
/// carries its name, any other pane is named by its window (#2116). `read` is [`agents_read`]'s
/// answer, and [`NoLabel::ListUnread`] stands for a label while the list is unread, as the window
/// would stand in for an agent's name. The one rule of [`label_of`] and of [`pane_dirs`]' labels,
/// which `msg who` prints (#2683).
fn row_label(f: &[&str], pane: Option<&Pane>, read: Result<(), &str>) -> Result<Label, NoLabel> {
    read.map_err(|_| NoLabel::ListUnread)?;
    Ok(match pane {
        Some(p) => p.full_label(),
        None => Pane {
            wher: f[Field::Wher.i()].into(),
            name: f[Field::Name.i()].into(),
            role: role_of(f),
            ..Default::default()
        }
        .full_label(),
    })
}

/// A pane can hold one multi-megabyte line, and the ANSI parser re-runs over the
/// whole preview each time it changes. Keep the newest 64 KB.
const PREVIEW_MAX: usize = 64 * 1024;

/// `None` when capture-pane fails: the pane is gone, which is not the same as
/// an empty preview and must never be drawn as a blank tile.
pub fn preview(id: &str, n: usize) -> Option<String> {
    if n == 0 {
        return Some(String::new());
    }
    let a = preview_args(id, n);
    let out = tmux(&a.iter().map(String::as_str).collect::<Vec<_>>())?;
    Some(shape_preview(&out, n))
}

/// The tmux argv of one preview's capture, the newest `n` rows of `id`. -J so
/// a wrap point cannot split an ANSI sequence and hand the parser halves.
pub fn preview_args(id: &str, n: usize) -> [String; 7] {
    ["capture-pane", "-ep", "-J", "-t", id, "-S", &format!("-{n}")].map(String::from)
}

/// A preview off the stdout of [`preview_args`]: its newest `n` lines, capped.
pub fn shape_preview(out: &str, n: usize) -> String {
    // #284: ansi-to-tui drops the rest of a line after an OSC 8 link that ends
    // in `ESC \`, the form tmux emits; no OSC draws anything in a preview
    let out = strip_osc(out);
    let lines: Vec<&str> = out.trim_end().lines().collect();
    cap(&lines[lines.len().saturating_sub(n)..].join("\n"))
}

/// The newest [`PREVIEW_MAX`] bytes of `text`. A cut can land inside an escape,
/// whose tail would read as text: it starts at the next line. A single line
/// longer than the cap keeps the cut.
fn cap(text: &str) -> String {
    let cut = snap(text, text.len().saturating_sub(PREVIEW_MAX));
    let start = match text[..cut].ends_with('\n') || cut == 0 {
        true => cut,
        false => text[cut..].find('\n').map_or(cut, |k| cut + k + 1),
    };
    text[start..].to_string()
}

/// #284: the right pane's screen, `n` rows of the selected agent's visible
/// screen, as [`view`] picks them. One fork: the capture, then the cursor, in
/// one tmux command, so the two describe the same moment. `None` when it fails.
pub fn screen(id: &str, n: usize) -> Option<String> {
    if n == 0 {
        return Some(String::new());
    }
    // no -S: the visible screen, so the blank rows below the cursor keep their
    // places; no -J, which would merge rows and move the cursor's off its row
    let out = tmux(&[
        "capture-pane",
        "-p",
        "-e",
        "-t",
        id,
        ";",
        "display-message",
        "-p",
        "-t",
        id,
        "#{cursor_flag} #{cursor_y}",
    ])?;
    let out = strip_osc(&out);
    let (body, cursor) = split_cursor(&out)?;
    let v = view(body, cursor, n);
    // the rows the cap took come back blank, so the newest stays where it was
    let kept = cap(&v);
    let lost = v.matches('\n').count() - kept.matches('\n').count();
    Some("\n".repeat(lost) + &kept)
}

/// A capture's rows and its cursor row, `None` when the cursor is hidden, off
/// the `#{cursor_flag} #{cursor_y}` line that ends it. `None` without that line.
pub fn split_cursor(out: &str) -> Option<(&str, Option<usize>)> {
    let out = out.strip_suffix('\n').unwrap_or(out);
    let (body, tail) = out.rsplit_once('\n').unwrap_or(("", out));
    let (flag, y) = tail.split_once(' ')?;
    let y: usize = y.parse().ok()?;
    match flag {
        "1" => Some((body, Some(y))),
        "0" => Some((body, None)),
        _ => None,
    }
}

/// The `rows` rows of a visible `screen` the pane shows. Its used part runs to
/// the cursor's row or the last row with text, whichever is lower; rows past it
/// are never content. A used part that fits is all of it from row 0, as the pane
/// looks. A taller one:
/// - with the cursor shown (vim, less, a shell): tmux's third-down rule, clamped
///   to the used rows. tmux's choose-tree preview (screen-write.c,
///   `screen_write_preview`) puts the view's top at `cursor_y - rows / 3`, so the
///   cursor sits a third down, and clamps it to the screen's height; here it is
///   clamped to `[0, used - rows]`. tmux's horizontal pan is not taken: a long
///   line is clipped.
/// - with the cursor hidden (Claude Code, htop): the view ends at the last row
///   with text.
pub fn view(screen: &str, cursor: Option<usize>, rows: usize) -> String {
    let mut lines: Vec<&str> = screen.split('\n').collect();
    let text = lines.iter().rposition(|l| !blank_row(l));
    let Some(end) = text.max(cursor) else {
        return String::new();
    };
    let used = end + 1;
    if lines.len() < used {
        lines.resize(used, "");
    }
    let top = match cursor {
        _ if used <= rows => 0,
        Some(c) => c.saturating_sub(rows / 3).min(used - rows),
        None => used - rows,
    };
    lines[top..top + rows.min(used)].join("\n")
}

/// A row whose only cells are blanks, colours or not.
fn blank_row(l: &str) -> bool {
    let mut rest = l;
    while let Some(k) = rest.find('\x1b') {
        if !rest[..k].trim().is_empty() {
            return false;
        }
        // a CSI runs to its final byte, 0x40..=0x7e; any other escape is two bytes
        let esc = &rest[k + 1..];
        let len = match esc.strip_prefix('[') {
            Some(csi) => csi.find(|c: char| ('\x40'..='\x7e').contains(&c)).map_or(csi.len(), |e| e + 1) + 1,
            None => esc.chars().next().map_or(0, char::len_utf8),
        };
        rest = &esc[len.min(esc.len())..];
    }
    rest.trim().is_empty()
}

/// `s` with every OSC sequence (`ESC ]` up to a BEL or `ESC \`) taken out. One
/// with no end ends at its line's end, so it never eats the next line.
fn strip_osc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(k) = rest.find("\x1b]") {
        out.push_str(&rest[..k]);
        let body = &rest[k + 2..];
        let end = body
            .char_indices()
            .find_map(|(i, c)| match c {
                '\x07' => Some(i + 1),
                '\x1b' if body[i + 1..].starts_with('\\') => Some(i + 2),
                '\n' => Some(i),
                _ => None,
            })
            .unwrap_or(body.len());
        rest = &body[end..];
    }
    out.push_str(rest);
    out
}

/// Pane text is rarely ASCII, and slicing a byte offset inside a glyph panics.
fn snap(s: &str, mut at: usize) -> usize {
    while at < s.len() && !s.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// `1 pane`, `2 panes`: a count and its noun, the noun's plural an `s` more.
pub fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The 5-column right rail: 32s, 7m12s, 1h04m, 3d. Seconds drop past ten
/// minutes and minutes past ten hours so a clipped digit never lies.
pub fn fmt_dur(s: u64) -> String {
    match s {
        0..60 => format!("{s}s"),
        60..600 if s.is_multiple_of(60) => format!("{}m", s / 60),
        60..600 => format!("{}m{:02}s", s / 60, s % 60),
        600..3600 => format!("{}m", s / 60),
        3600..36000 => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
        36000..86400 => format!("{}h", s / 3600),
        // clamped: 10000d is six columns and the rail would eat its leading digit
        _ => format!("{}d", (s / 86400).min(9999)),
    }
}

/// Truncate right to `n` display columns with `…`. Counts chars, not bytes.
pub fn trunc(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= n {
        return s.into();
    }
    if n == 0 {
        return String::new();
    }
    c[..n - 1].iter().collect::<String>() + "…"
}

/// Paths truncate left: `…/tmux-cockpit/review/14-…`.
pub fn trunc_left(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= n {
        return s.into();
    }
    if n == 0 {
        return String::new();
    }
    "…".to_string() + &c[c.len() - (n - 1)..].iter().collect::<String>()
}

/// Word-wrap to at most `max` lines of `w` columns; the last line ends in `…`
/// if text remains.
pub fn wrap(s: &str, w: usize, max: usize) -> Vec<String> {
    if w == 0 || max == 0 {
        return vec![];
    }
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let need = if cur.is_empty() {
            word.chars().count()
        } else {
            cur.chars().count() + 1 + word.chars().count()
        };
        if need > w && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            if out.len() == max {
                let last = out.pop().unwrap();
                out.push(trunc(&format!("{last} {word}"), w));
                return out;
            }
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
        while cur.chars().count() > w {
            // one word longer than the line: hard-split it
            let head: String = cur.chars().take(w).collect();
            let rest: String = cur.chars().skip(w).collect();
            out.push(head);
            cur = rest;
            if out.len() == max {
                let last = out.pop().unwrap();
                out.push(trunc(&last, w));
                return out;
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// branch popup (#246)
pub mod branches;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::mpsc;

    /// #2876: each part in whole ms, and other the time of the job no part names, none past it.
    #[test]
    fn parts_line_names_each_part_and_the_rest_as_other() {
        let ms = Duration::from_millis;
        let p = Parts {
            list: ms(12),
            options: ms(701),
            accounts: ms(3),
            rows: ms(40),
            previews: ms(5),
        };
        let line = "list-panes=12ms options=701ms accounts=3ms rows=40ms previews=5ms other=239ms";
        assert_eq!(p.line(ms(1000)), line);
        assert!(p.line(ms(700)).ends_with(" other=0ms"), "{}", p.line(ms(700)));
    }

    /// #2646: a loaded mark names its claude after `loaded `; a held mark, or any other, names none.
    #[test]
    fn a_loaded_mark_names_its_claude() {
        assert_eq!(loaded_claude("loaded 4242:987654"), Some("4242:987654"));
        assert_eq!(loaded_claude("held"), None);
        assert_eq!(loaded_claude(""), None);
        assert_eq!(loaded_claude("loaded"), None, "no space, no claude");
    }

    /// tmux answers `display-message -t` for a pane that is not there with an empty line and
    /// exit 0 (its `-t` may fail quietly), so the pane's own id says whether it answered.
    #[test]
    fn a_pane_answers_for_itself_or_not_at_all() {
        assert_eq!(pane_answer("%1", "%1\u{1f}0b5e7c1a\n"), Some("0b5e7c1a".into()));
        assert_eq!(pane_answer("%1", "%1\u{1f}\n"), Some(String::new()), "there, not marked yet");
        assert_eq!(pane_answer("%1", "\u{1f}\n"), None, "closed, or never there");
        assert_eq!(pane_answer("%1", "%10\u{1f}x\n"), None, "another pane answered");
    }

    /// A process table for [`launch_by`]: pid, parent, comm and environment, None where it cannot
    /// be read.
    type ProcRow = (&'static str, &'static str, &'static str, Option<&'static [u8]>);

    fn proc_table(rows: &'static [ProcRow]) -> impl Fn(&str, &str) -> Option<Vec<u8>> {
        move |pid: &str, name: &str| {
            let &(_, parent, comm, env) = rows.iter().find(|r| r.0 == pid)?;
            match name {
                "stat" => Some(format!("{pid} ({comm}) S {parent} {pid} {pid} 0 {pid}").into_bytes()),
                "comm" => Some(format!("{comm}\n").into_bytes()),
                "environ" => env.map(<[u8]>::to_vec),
                _ => None,
            }
        }
    }

    /// What Claude Code gives every hook it runs, the nested one's and the top one's alike.
    const HOOK_ENV: Option<&[u8]> = Some(b"CLAUDECODE=1\0CLAUDE_CODE_CHILD_SESSION=1\0TMUX_PANE=%1\0");

    /// #1750: the claude nearest above the hook is nested when its own environment holds
    /// CLAUDE_CODE_CHILD_SESSION=1, never the hook's, and another claude is above it. A marker with
    /// no claude above was inherited, from a tmux server, a screen or a launcher, and is top. No
    /// claude above the hook is no answer, and a process the walk cannot read is said.
    #[test]
    fn the_claude_above_a_hook_is_nested_when_its_own_environment_has_child_session() {
        // 9 the hook, 8 agent-state, 7 the claude that ran it, 6 a shell, 5 a claude above that
        static TOP: [ProcRow; 4] = [
            ("9", "8", "cockpit-tui", HOOK_ENV),
            ("8", "7", "agent-state", HOOK_ENV),
            ("7", "6", "claude", Some(b"HOME=/h\0TMUX_PANE=%1\0")),
            ("6", "1", "bash", Some(b"")),
        ];
        static NESTED: [ProcRow; 5] = [
            ("9", "8", "cockpit-tui", HOOK_ENV),
            ("8", "7", "agent-state", HOOK_ENV),
            (
                "7",
                "6",
                "2.1.318",
                Some(b"TMUX_PANE=%1\0CLAUDE_CODE_CHILD_SESSION=1\0PWD=/x\xff\0"),
            ),
            ("6", "5", "bash", Some(b"CLAUDE_CODE_CHILD_SESSION=1\0")),
            ("5", "1", "claude", Some(b"TMUX_PANE=%1\0")),
        ];
        static INHERITED: [ProcRow; 4] = [
            ("9", "8", "cockpit-tui", HOOK_ENV),
            ("8", "7", "claude", Some(b"CLAUDE_CODE_CHILD_SESSION=1\0")),
            ("7", "6", "bash", Some(b"CLAUDE_CODE_CHILD_SESSION=1\0")),
            ("6", "1", "tmux: server", Some(b"CLAUDE_CODE_CHILD_SESSION=1\0")),
        ];
        static NO_MARKER_ABOVE: [ProcRow; 3] = [
            ("9", "8", "cockpit-tui", HOOK_ENV),
            ("8", "7", "claude", Some(b"PWD=/x\xff\0")),
            ("7", "1", "claude", Some(b"")),
        ];
        static OTHER_VALUE: [ProcRow; 3] = [
            ("9", "8", "cockpit-tui", HOOK_ENV),
            (
                "8",
                "7",
                "claude",
                Some(b"CLAUDE_CODE_CHILD_SESSION=0\0XCLAUDE_CODE_CHILD_SESSION=1\0"),
            ),
            ("7", "1", "claude", Some(b"")),
        ];
        static NONE: [ProcRow; 3] = [
            ("9", "8", "cockpit-tui", HOOK_ENV),
            ("8", "2", "agent-state", HOOK_ENV),
            ("2", "1", "bash", Some(b"CLAUDE_CODE_CHILD_SESSION=1\0")),
        ];
        static LOOP: [ProcRow; 2] = [("9", "8", "cockpit-tui", HOOK_ENV), ("8", "8", "bash", Some(b""))];
        static NO_ENV: [ProcRow; 2] = [("9", "8", "cockpit-tui", HOOK_ENV), ("8", "1", "claude", None)];
        let at = |rows: &'static [ProcRow]| launch_by("9", proc_table(rows));
        assert_eq!(at(&TOP), Launch::Top, "the pane's own claude");
        assert_eq!(at(&NESTED), Launch::Nested, "a claude -p from a tool, a PWD not UTF-8");
        assert_eq!(at(&INHERITED), Launch::Top, "a marker with no claude above");
        assert_eq!(
            at(&NO_MARKER_ABOVE),
            Launch::Top,
            "a claude above, no marker: Claude Code before 2.1.172"
        );
        assert_eq!(at(&OTHER_VALUE), Launch::Top, "only =1, a whole entry");
        assert_eq!(at(&NONE), Launch::NoClaude, "no claude up to pid 1");
        assert_eq!(at(&LOOP), Launch::NoClaude, "a looping chain ends");
        let unread = |s: &str| Launch::Unread(s.to_string());
        assert_eq!(at(&NO_ENV), unread("cannot read the environment of claude 8"));
        let no_stat = |pid: &str, name: &str| match (pid, name) {
            ("9", "stat") => Some(b"9 (cockpit-tui) S 8".to_vec()),
            ("8", "comm") => Some(
                b"agent-state
"
                .to_vec(),
            ),
            _ => None,
        };
        assert_eq!(
            launch_by("9", no_stat),
            unread("cannot read the parent of process 8"),
            "a stat on the way"
        );
        let no_comm = |pid: &str, name: &str| match (pid, name) {
            ("9", "stat") => Some(b"9 (cockpit-tui) S 8".to_vec()),
            _ => None,
        };
        assert_eq!(
            launch_by("9", no_comm),
            unread("cannot read the name of process 8"),
            "a comm on the way"
        );
        let cut = vec![b'x'; CMDLINE_MAX as usize];
        let long = |pid: &str, name: &str| match (pid, name) {
            ("9", "stat") => Some(b"9 (cockpit-tui) S 8".to_vec()),
            ("8", "comm") => Some(b"claude\n".to_vec()),
            ("8", "environ") => Some(cut.clone()),
            _ => None,
        };
        assert_eq!(
            launch_by("9", long),
            unread("cannot read the environment of claude 8"),
            "an environment the cap may have cut"
        );
    }

    /// #1602: a warning line is a whole number from 0 to 100, and unset is its default. Anything
    /// else is refused.
    #[test]
    fn a_warning_line_is_a_whole_number_from_0_to_100() {
        for (v, want) in [("", Ok(10)), (" 0 ", Ok(0)), ("100", Ok(100)), ("007", Ok(7))] {
            assert_eq!(warn_line(v, 10), want, "{v:?}");
        }
        for v in ["101", "256", "-1", "+5", "5%", "x", "1 0"] {
            assert!(warn_line(v, 10).is_err(), "{v:?}");
        }
    }

    /// #1602: the pace mark is 15 points or more over the share of the week gone when the reading
    /// was taken, and not in the first 24 hours after the reset.
    #[test]
    fn a_weekly_window_is_ahead_at_15_points_over_after_its_first_day() {
        let w = |used: u8, left: u64| Window { used, left, warn: false };
        assert!(ahead(w(65, WEEK / 2), 0), "50% gone, 65% used");
        assert!(!ahead(w(64, WEEK / 2), 0), "50% gone, 64% used");
        assert!(ahead(w(100, WEEK - 86400), 0), "a day gone");
        assert!(!ahead(w(100, WEEK - 86399), 0), "a second short of a day");
        assert!(!ahead(w(100, WEEK + 3600), 0), "a reset over a week away");
        // the week gone is the reading's: an hour old, it is an hour less than at the fetch
        assert!(ahead(w(65, WEEK / 2 - 3600), 3600), "50% gone when read");
        assert!(!ahead(w(65, WEEK / 2 - 3600), 0), "50% and an hour gone when read");
    }

    /// The board's doing line for each tool shape must equal the history reader's
    /// label (tlabel), save for the 160-char cap and control handling: the cases
    /// are short and clean.
    #[test]
    fn read_facts_labels_each_tool_by_what_it_does() {
        for l in include_str!("../../tests/fixtures/tool-labels/cases.jsonl").lines() {
            let c: Value = serde_json::from_str(l).unwrap();
            let row = serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "t1", "name": c[0], "input": c[1]}]}});
            assert_eq!(parse(vec![row.to_string()]).tool, c[2].as_str().unwrap(), "{l}");
        }
    }

    fn pane(id: &str, state: State) -> Pane {
        Pane {
            id: id.into(),
            state,
            ..Default::default()
        }
    }

    /// #1506: the transcript fold puts the open main-thread AskUserQuestion on the pane, read
    /// whole, and its question in `msg`; once a tool_result closes it, the pane holds none.
    #[test]
    fn the_fold_puts_the_open_ask_on_the_pane_and_a_closed_one_is_none() {
        let root = std::env::temp_dir().join(format!("cockpit-ask-pane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("p")).unwrap();
        let path = root.join("p/s.jsonl");
        let opt = path.display().to_string();
        let q = serde_json::json!({"question": "Merge it?", "header": "Merge", "multiSelect": false,
            "options": [{"label": "Yes", "description": "squash"}, {"label": "No", "description": "wait"}]});
        let call = serde_json::json!({"type": "tool_use", "id": "toolu_1", "name": "AskUserQuestion", "input": {"questions": [q]}});
        let ask = serde_json::json!({"type": "assistant", "message": {"content": [call]}});
        std::fs::write(&path, format!("{ask}\n")).unwrap();
        let mut p = pane("%1", State::NeedsInput);
        read_transcript(&mut p, &opt, std::slice::from_ref(&root));
        let got = p.ask.as_ref().expect("the open ask is on the pane");
        assert_eq!((got.use_id.as_str(), got.questions.len()), ("toolu_1", 1));
        assert_eq!(got.questions[0].options[1].label, "No");
        assert_eq!(p.msg, "Merge it?");
        let block = serde_json::json!({"type": "tool_result", "tool_use_id": "toolu_1", "content": "Yes"});
        let result = serde_json::json!({"type": "user", "message": {"content": [block]}});
        std::fs::write(&path, format!("{ask}\n{result}\n")).unwrap();
        read_transcript(&mut p, &opt, std::slice::from_ref(&root));
        assert_eq!(p.ask, None, "a closed ask is none");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1506: another ask in the place of the one shown changes the pane's hash, so the board's
    /// redraw gate lets it through.
    #[test]
    fn another_ask_changes_the_panes_hash() {
        let h = |p: &Pane| {
            let mut s = DefaultHasher::new();
            p.hash(&mut s);
            s.finish()
        };
        let asking = |id: &str| Pane {
            ask: Some(crate::ask::model::Ask {
                use_id: id.into(),
                questions: vec![],
            }),
            ..pane("%1", State::NeedsInput)
        };
        assert_ne!(h(&asking("toolu_1")), h(&asking("toolu_2")));
        assert_ne!(h(&asking("toolu_1")), h(&pane("%1", State::NeedsInput)));
    }

    /// A fake scan: rev-parse places each path in a repo whose root is the path
    /// and whose loc is "loc", and each count is "clean". `on_locate` runs first
    /// in the rev-parse step and `on_count` in the count, each with the path.
    fn fake(on_locate: impl Fn(&str) + Send + Sync + 'static, on_count: impl Fn(&str) + Send + Sync + 'static) -> GitScan {
        GitScan {
            locate: Arc::new(move |d: &str| {
                on_locate(d);
                fleet::Located::Repo {
                    root: d.into(),
                    gitdir: d.into(),
                    loc: "loc".into(),
                }
            }),
            count: Arc::new(move |root: &str, _: &str| {
                on_count(root);
                "clean".into()
            }),
        }
    }

    /// A scan that answers each path with itself as its root and counts the paths asked.
    fn counted(n: &Arc<AtomicUsize>) -> GitScan {
        let n = Arc::clone(n);
        fake(
            move |_: &str| {
                n.fetch_add(1, SeqCst);
            },
            |_: &str| {},
        )
    }

    /// 50 dirs met in one tick must not all expire in one tick: over 30 s of
    /// 1 s ticks no tick fetches more than 20 of them, and no dir waits
    /// longer than the 10 s TTL (plus the tick) between two fetches.
    #[test]
    fn git_first_fetches_spread_and_stay_inside_the_ttl() {
        let dirs: Vec<String> = (0..50).map(|i| format!("/r/{i}")).collect();
        let mut ps: Vec<Pane> = (0..50).map(|i| pane(&format!("%{i}"), State::Running)).collect();
        let (mut c, t0) = (GitCache::default(), Instant::now());
        let (n, mut last) = (Arc::new(AtomicUsize::new(0)), HashMap::new());
        let (mut worst_tick, mut worst_gap) = (0, 0);
        for s in 0..=30u64 {
            let (before, now) = (n.load(SeqCst), t0 + Duration::from_secs(s));
            fill_git_at(&mut c, &mut ps, &dirs, now, GIT_WAIT, &counted(&n));
            if s > 0 {
                worst_tick = worst_tick.max(n.load(SeqCst) - before); // tick 0 is the cold fetch of all 50
            }
            for d in dirs.iter().filter(|d| c.facts[*d].at == now) {
                worst_gap = worst_gap.max(s - last.insert(d, s).unwrap_or(s));
            }
        }
        assert!(worst_tick <= 20, "a tick refetched {worst_tick} dirs");
        assert!(worst_gap <= 10, "a dir waited {worst_gap} s");
    }

    fn git_ok(dir: &std::path::Path, args: &[&str]) {
        let st = std::process::Command::new("git").arg("-C").arg(dir).args(args).status().unwrap();
        assert!(st.success(), "git {args:?}");
    }

    /// The diff stat counts unstaged edits, which no index or HEAD stamp shows:
    /// an edit made after a fetch is on the row within the TTL, tick by tick.
    #[test]
    fn git_unstaged_edit_shows_within_the_ttl() {
        let d = std::env::temp_dir().join(format!("cockpit-fillgit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        git_ok(&d, &["init", "-q", "-b", "main"]);
        std::fs::write(d.join("f"), "a\n").unwrap();
        git_ok(&d, &["add", "f"]);
        git_ok(&d, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"]);
        let dir = d.display().to_string();
        let mut ps = vec![pane("%1", State::Running)];
        let (mut c, t0) = (GitCache::default(), Instant::now());
        let real = GitScan::real();
        fill_git_at(&mut c, &mut ps, std::slice::from_ref(&dir), t0, GIT_WAIT, &real);
        assert_eq!(ps[0].pm, "clean");
        // past the first (jittered) expiry, so the 10 s period is what is tested
        let at = |s| t0 + Duration::from_secs(s);
        (1..=10).for_each(|s| fill_git_at(&mut c, &mut ps, std::slice::from_ref(&dir), at(s), GIT_WAIT, &real));
        std::fs::write(d.join("f"), "a\nb\n").unwrap(); // unstaged: index and HEAD stay put
        let seen = (11..=20)
            .find(|s| {
                fill_git_at(&mut c, &mut ps, std::slice::from_ref(&dir), at(*s), GIT_WAIT, &real);
                ps[0].pm == "+1 -0"
            })
            .expect("the unstaged edit never reached the row")
            - 10;
        let _ = std::fs::remove_dir_all(&d);
        assert!(seen <= 10, "shown after {seen} s");
    }

    /// Five flips inside the gap cost one fetch, at the gap; a flip on an old
    /// entry still refetches at once.
    #[test]
    fn git_state_flips_debounce_to_one_fetch_per_dir() {
        let dirs = vec!["/r/a".to_string(), "/r/a".to_string()];
        let mut ps = vec![pane("%1", State::Running), pane("%2", State::Running)];
        let (mut c, t0, n) = (GitCache::default(), Instant::now(), Arc::new(AtomicUsize::new(0)));
        let ms = |m| t0 + Duration::from_millis(m);
        fill_git_at(&mut c, &mut ps, &dirs, ms(0), GIT_WAIT, &counted(&n));
        assert_eq!(n.load(SeqCst), 1, "two panes, one dir, one fetch");
        c.facts.get_mut("/r/a").unwrap().due = ms(60_000); // only flips can refetch now
        for (i, m) in [200, 400, 600, 800, 1000].into_iter().enumerate() {
            let st = if i % 2 == 0 { State::Done } else { State::Running };
            (ps[0].state, ps[1].state) = (st, st);
            fill_git_at(&mut c, &mut ps, &dirs, ms(m), GIT_WAIT, &counted(&n));
        }
        assert_eq!(n.load(SeqCst), 1, "flips inside the gap fetched");
        fill_git_at(&mut c, &mut ps, &dirs, ms(3000), GIT_WAIT, &counted(&n));
        assert_eq!(n.load(SeqCst), 2, "the debounced flip is fetched once, at the gap");
        fill_git_at(&mut c, &mut ps, &dirs, ms(3500), GIT_WAIT, &counted(&n));
        assert_eq!(n.load(SeqCst), 2, "and not again");
        ps[0].state = State::Error; // an entry older than the gap refetches at once
        fill_git_at(&mut c, &mut ps, &dirs, ms(7000), GIT_WAIT, &counted(&n));
        assert_eq!(n.load(SeqCst), 3);
    }

    /// #2363: the step in which [`gated`] holds a dir: its rev-parse, or its count.
    #[derive(Clone, Copy)]
    enum Hold {
        Locate,
        Count,
    }

    /// #2363: a fake scan that answers each path as [`fake`] does, except that
    /// a dir under `/r/slow` waits in the step `hold` names until `go` sends
    /// (or its sender is gone, or 30 s pass), and counts the rev-parses of each
    /// path.
    fn gated(hold: Hold, go: mpsc::Receiver<()>, calls: &Arc<Mutex<HashMap<String, usize>>>) -> GitScan {
        let go = Mutex::new(go);
        let wait = move |d: &str| {
            if d.starts_with("/r/slow") {
                let _ = go.lock().unwrap().recv_timeout(Duration::from_secs(30));
            }
        };
        let calls = Arc::clone(calls);
        let tally = move |d: &str| *calls.lock().unwrap().entry(d.to_string()).or_default() += 1;
        match hold {
            Hold::Locate => fake(
                move |d: &str| {
                    tally(d);
                    wait(d);
                },
                |_: &str| {},
            ),
            Hold::Count => fake(tally, wait),
        }
    }

    /// One [`fill_git_at`] on a thread of its own, so a read that waits on the slow
    /// scan fails here instead of hanging the test: the cache and panes back, or a
    /// panic past [`GIT_WAIT`] and a margin.
    fn read_bounded(mut c: GitCache, mut ps: Vec<Pane>, dirs: &[String], now: Instant, scan: &GitScan) -> (GitCache, Vec<Pane>) {
        let (tx, rx) = mpsc::channel();
        let (dirs, scan) = (dirs.to_vec(), scan.clone());
        std::thread::spawn(move || {
            fill_git_at(&mut c, &mut ps, &dirs, now, GIT_WAIT, &scan);
            let _ = tx.send((c, ps));
        });
        rx.recv_timeout(GIT_WAIT + Duration::from_millis(1500))
            .expect("the read waited on the slow scan")
    }

    /// #2363: one slow dir holds up no read. The read ends near [`GIT_WAIT`], the
    /// other dir has its facts, and the slow one, whose rev-parse hangs, has none
    /// yet: no loc, and git slow. Once its scan lands, a later read has its
    /// facts, and keeps them while a refresh of the dir outlives the wait.
    #[test]
    fn git_a_slow_scan_holds_up_no_read() {
        let dirs = vec!["/r/fast".to_string(), "/r/slow".to_string()];
        let ps = vec![pane("%1", State::Running), pane("%2", State::Running)];
        let (go, calls) = (mpsc::channel(), Arc::new(Mutex::new(HashMap::new())));
        let scan = gated(Hold::Locate, go.1, &calls);
        let (c, ps) = read_bounded(GitCache::default(), ps, &dirs, Instant::now(), &scan);
        let got = |ps: &[Pane]| ps.iter().map(|p| (p.loc.clone(), p.pm.clone())).collect::<Vec<_>>();
        let slow = (String::new(), fleet::GIT_SLOW.to_string());
        assert_eq!(got(&ps), [("loc".into(), "clean".into()), slow]);
        go.0.send(()).unwrap();
        let (mut c, mut ps) = (c, ps);
        for _ in 0..50 {
            (c, ps) = read_bounded(c, ps, &dirs, Instant::now(), &scan);
            if ps[1].pm != fleet::GIT_SLOW {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(
            (ps[1].loc.as_str(), ps[1].pm.as_str(), ps[1].root.as_str()),
            ("loc", "clean", "/r/slow")
        );
        // a refresh that outlives the wait keeps the facts the dir had
        c.facts.get_mut("/r/slow").unwrap().due = Instant::now();
        let (_, ps) = read_bounded(c, ps, &dirs, Instant::now(), &scan);
        let _ = go.0.send(());
        assert_eq!(ps[1].pm, "clean", "a dir with facts keeps them while its refresh runs");
    }

    /// #2363: a read whose scans all land goes on at once, never waiting out
    /// [`GIT_WAIT`]: ten reads that each scan three dirs take well under ten of it.
    #[test]
    fn git_a_read_ends_once_its_scans_land() {
        let dirs: Vec<String> = (0..3).map(|i| format!("/r/{i}")).collect();
        let mut ps: Vec<Pane> = (0..3).map(|i| pane(&format!("%{i}"), State::Running)).collect();
        let (mut c, t0, n) = (GitCache::default(), Instant::now(), Arc::new(AtomicUsize::new(0)));
        for s in 0..10 {
            fill_git_at(&mut c, &mut ps, &dirs, t0 + GIT_TTL * 2 * s, GIT_WAIT, &counted(&n));
        }
        let took = t0.elapsed();
        assert_eq!(n.load(SeqCst), 30, "each read scans the three dirs");
        assert!(took < GIT_WAIT * 5, "ten reads took {took:?}");
    }

    /// #2363: while a dir's scan runs, a later read starts no second scan of it,
    /// whether its rev-parse hangs or only its count, after its loc has landed.
    #[test]
    fn git_a_dir_in_flight_is_not_scanned_again() {
        for (hold, loc) in [(Hold::Locate, ""), (Hold::Count, "loc")] {
            let dirs = vec!["/r/slow".to_string()];
            let (go, calls) = (mpsc::channel(), Arc::new(Mutex::new(HashMap::new())));
            let scan = gated(hold, go.1, &calls);
            let ps = vec![pane("%1", State::Running)];
            let t0 = Instant::now();
            let (c, ps) = read_bounded(GitCache::default(), ps, &dirs, t0, &scan);
            let (_, ps) = read_bounded(c, ps, &dirs, t0 + GIT_TTL * 2, &scan);
            let n = calls.lock().unwrap().get("/r/slow").copied();
            drop(go.0);
            assert_eq!((n, ps[0].loc.as_str(), ps[0].pm.as_str()), (Some(1), loc, fleet::GIT_SLOW));
        }
    }

    /// A dir whose count outlives the wait shows its repo and branch at once,
    /// with git slow for its counts, and its root; its counts land at a later
    /// read, and a refresh whose count outlives the wait keeps them, not the
    /// loc that refresh found first.
    #[test]
    fn git_a_slow_count_shows_the_loc() {
        let dirs = vec!["/r/fast".to_string(), "/r/slow".to_string()];
        let ps = vec![pane("%1", State::Running), pane("%2", State::Running)];
        let (go, calls) = (mpsc::channel(), Arc::new(Mutex::new(HashMap::new())));
        let scan = gated(Hold::Count, go.1, &calls);
        let got = |ps: &[Pane]| ps.iter().map(|p| (p.loc.clone(), p.pm.clone(), p.root.clone())).collect::<Vec<_>>();
        let row = |pm: &str, root: &str| ("loc".to_string(), pm.to_string(), root.to_string());
        let (c, ps) = read_bounded(GitCache::default(), ps, &dirs, Instant::now(), &scan);
        assert_eq!(got(&ps), [row("clean", "/r/fast"), row(fleet::GIT_SLOW, "/r/slow")]);
        go.0.send(()).unwrap();
        landed_mark(&c, "/r/slow");
        let (mut c, ps) = read_bounded(c, ps, &dirs, Instant::now(), &scan);
        assert_eq!(got(&ps)[1], row("clean", "/r/slow"));
        c.facts.get_mut("/r/slow").unwrap().due = Instant::now();
        let (_, ps) = read_bounded(c, ps, &dirs, Instant::now(), &scan);
        drop(go.0);
        assert_eq!(got(&ps)[1], row("clean", "/r/slow"), "a refresh's loc does not replace the counts");
    }

    /// The board's read waits for no scan: a dir whose scan runs reads blank
    /// ([`fleet::GIT_PENDING`]) at once, with no loc while its rev-parse runs.
    #[test]
    fn git_a_read_that_does_not_wait_marks_a_young_scan_pending() {
        let dirs = vec!["/r/slow".to_string()];
        let mut ps = vec![pane("%1", State::Running)];
        let (go, calls) = (mpsc::channel(), Arc::new(Mutex::new(HashMap::new())));
        let scan = gated(Hold::Locate, go.1, &calls);
        let (mut c, t0) = (GitCache::default(), Instant::now());
        fill_git_at(&mut c, &mut ps, &dirs, t0, Duration::ZERO, &scan);
        let took = t0.elapsed();
        drop(go.0);
        assert!(took < GIT_WAIT / 2, "the read waited {took:?}");
        assert_eq!((ps[0].loc.as_str(), ps[0].pm.as_str()), ("", fleet::GIT_PENDING));
    }

    /// Once its scan is [`GIT_WAIT`] old on the real clock, whatever `now` the
    /// reads are given, the dir reads git slow, with its repo and branch as its
    /// rev-parse answered.
    #[test]
    fn git_a_pending_scan_reads_git_slow_past_the_wait() {
        let dirs = vec!["/r/slow".to_string()];
        let mut ps = vec![pane("%1", State::Running)];
        let (go, calls) = (mpsc::channel(), Arc::new(Mutex::new(HashMap::new())));
        let scan = gated(Hold::Count, go.1, &calls);
        let (mut c, t0) = (GitCache::default(), Instant::now());
        fill_git_at(&mut c, &mut ps, &dirs, t0, Duration::ZERO, &scan);
        assert_eq!(ps[0].pm, fleet::GIT_PENDING);
        std::thread::sleep(GIT_WAIT + Duration::from_millis(100));
        fill_git_at(&mut c, &mut ps, &dirs, t0, Duration::ZERO, &scan);
        drop(go.0);
        let got = (ps[0].loc.as_str(), ps[0].pm.as_str(), ps[0].root.as_str());
        assert_eq!(got, ("loc", fleet::GIT_SLOW, "/r/slow"));
    }

    /// Every rev-parse runs before any count: with every worker held in a count,
    /// one dir more still gets its loc in the same read.
    #[test]
    fn git_every_loc_lands_before_a_count_holds_a_worker() {
        let mut dirs: Vec<String> = (0..fleet::PARALLEL).map(|i| format!("/r/slow{i}")).collect();
        dirs.push("/r/z".into());
        let ps: Vec<Pane> = dirs.iter().map(|d| pane(d, State::Running)).collect();
        let (go, calls) = (mpsc::channel(), Arc::new(Mutex::new(HashMap::new())));
        let scan = gated(Hold::Count, go.1, &calls);
        let (_, ps) = read_bounded(GitCache::default(), ps, &dirs, Instant::now(), &scan);
        drop(go.0);
        let locs: Vec<&str> = ps.iter().map(|p| p.loc.as_str()).collect();
        assert_eq!(locs, vec!["loc"; dirs.len()]);
    }

    /// A dir met for the first time keeps the spread first life (2 s to
    /// [`GIT_TTL`]) when its counts land at a later read than its loc.
    #[test]
    fn git_counts_after_a_loc_get_a_first_life() {
        let dirs: Vec<String> = (0..5).map(|i| format!("/r/slow{i}")).collect();
        let ps: Vec<Pane> = dirs.iter().map(|d| pane(d, State::Running)).collect();
        let (go, calls) = (mpsc::channel(), Arc::new(Mutex::new(HashMap::new())));
        let scan = gated(Hold::Count, go.1, &calls);
        let t0 = Instant::now();
        let (c, ps) = read_bounded(GitCache::default(), ps, &dirs, t0, &scan);
        assert!(dirs.iter().all(|d| !c.facts[d].counted), "the counts were held");
        drop(go.0);
        dirs.iter().for_each(|d| landed_mark(&c, d));
        let (c, _) = read_bounded(c, ps, &dirs, t0, &scan);
        let lives: Vec<Duration> = dirs.iter().map(|d| c.facts[d].due - c.facts[d].at).collect();
        assert!(dirs.iter().all(|d| c.facts[d].counted), "the counts landed");
        assert!(lives.iter().any(|l| *l < GIT_TTL), "no spread: {lives:?}");
    }

    /// A dir is scanned again [`GIT_SCAN_K`] times as long as its scan took,
    /// never sooner than [`GIT_TTL`] and never later than [`GIT_TTL_MAX`].
    #[test]
    fn git_life_stretches_with_the_scan_and_is_capped() {
        let ms = Duration::from_millis;
        let lives = [10, 2_500, 4_500, 10_000].map(|m| git_life(ms(m)));
        assert_eq!(lives, [GIT_TTL, GIT_TTL, ms(18_000), GIT_TTL_MAX]);
    }

    /// A fake scan that answers each path as [`fake`] does, except that `/r/slow`
    /// takes 3 s in the step `hold` names, and counts the rev-parses of each path.
    fn sleepy(hold: Hold, calls: &Arc<Mutex<HashMap<String, usize>>>) -> GitScan {
        let calls = Arc::clone(calls);
        let nap = move |d: &str| {
            if d == "/r/slow" {
                std::thread::sleep(Duration::from_secs(3));
            }
        };
        let tally = move |d: &str| *calls.lock().unwrap().entry(d.to_string()).or_default() += 1;
        match hold {
            Hold::Locate => fake(
                move |d: &str| {
                    tally(d);
                    nap(d);
                },
                |_: &str| {},
            ),
            Hold::Count => fake(tally, nap),
        }
    }

    /// Waits until the whole scan of `d` has landed, not only its loc, at most 10 s.
    fn landed_mark(c: &GitCache, d: &str) {
        let (lock, cv) = &*c.landed;
        let (g, t) = cv
            .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(10), |m| {
                !matches!(m.get(d), Some(fleet::Landing::Done(..)))
            })
            .unwrap();
        drop(g);
        assert!(!t.timed_out(), "the scan of {d} never landed");
    }

    /// A dir whose count took 3 s is scanned again 12 s after it landed, not 10;
    /// a quick dir scanned in the same read is back at 10 s, as its own scan
    /// is what counts, and the slow one is back before 20 s.
    #[test]
    fn git_a_slow_scan_comes_back_later() {
        slow_scan_comes_back_later(Hold::Count);
    }

    /// The same for a dir whose rev-parse took the 3 s: the time a scan
    /// carries is its rev-parse plus its count.
    #[test]
    fn git_a_slow_rev_parse_comes_back_later() {
        slow_scan_comes_back_later(Hold::Locate);
    }

    /// [`git_a_slow_scan_comes_back_later`] with `/r/slow` slow in the step `hold` names.
    fn slow_scan_comes_back_later(hold: Hold) {
        let dirs = vec!["/r/fast".to_string(), "/r/slow".to_string()];
        let ps = vec![pane("%1", State::Running), pane("%2", State::Running)];
        let calls = Arc::new(Mutex::new(HashMap::new()));
        let scan = sleepy(hold, &calls);
        let count = |d: &str| calls.lock().unwrap().get(d).copied().unwrap_or(0);
        let t0 = Instant::now();
        // first sight of both: fast lands in the read, slow at a later one
        let (c, ps) = read_bounded(GitCache::default(), ps, &dirs, t0, &scan);
        landed_mark(&c, "/r/slow");
        let (mut c, ps) = read_bounded(c, ps, &dirs, t0, &scan);
        // both refetched in one read: these lives are the ones under test
        let t1 = t0 + Duration::from_millis(1);
        dirs.iter().for_each(|d| c.facts.get_mut(d).unwrap().due = t1);
        let (c, ps) = read_bounded(c, ps, &dirs, t1, &scan);
        landed_mark(&c, "/r/slow");
        let (c, ps) = read_bounded(c, ps, &dirs, t1, &scan);
        assert_eq!((count("/r/fast"), count("/r/slow")), (2, 2));
        let (c, ps) = read_bounded(c, ps, &dirs, t1 + Duration::from_secs(11), &scan);
        assert_eq!((count("/r/fast"), count("/r/slow")), (3, 2), "at 11 s: fast again, slow not yet");
        let (c, _) = read_bounded(c, ps, &dirs, t1 + GIT_TTL * 2, &scan);
        assert_eq!(count("/r/slow"), 3, "the slow dir is back by 20 s");
        landed_mark(&c, "/r/slow");
    }

    /// A fake `/proc`: `kids` maps pid to one `children` string per task.
    fn fake_proc(kids: &[(&str, &[&str])]) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!("cockpit-proc-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(root.join("self/task")).unwrap();
        for (pid, tasks) in kids {
            for (i, c) in tasks.iter().enumerate() {
                let d = root
                    .join(pid)
                    .join("task")
                    .join(format!("{}", pid.parse::<u32>().unwrap() + i as u32));
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("children"), c).unwrap();
            }
        }
        root
    }

    fn pids(root: &std::path::Path, pid: &str) -> Option<Vec<String>> {
        let r = proc_tree(root, pid);
        std::fs::remove_dir_all(root).unwrap();
        r
    }

    /// #2838: a stat for each of `procs` under `root`, `(pid, session)`, as /proc writes one:
    /// the comm in parens, then state, parent, process group and session.
    fn fake_stat(root: &std::path::Path, procs: &[(&str, &str)]) {
        for (pid, sess) in procs {
            std::fs::write(root.join(pid).join("stat"), format!("{pid} (x y) S 1 {sess} {sess} 0 -1 0\n")).unwrap();
        }
    }

    /// #2838: [`bg_under`] on `root`, which it then removes.
    fn bg_at(root: &std::path::Path, claude: &str) -> BgTree {
        let r = bg_under(root, claude);
        std::fs::remove_dir_all(root).unwrap();
        r
    }

    /// #2838: an MCP server or helper stays in its claude's session, which the claude leads when the
    /// pane runs it: no background command.
    #[test]
    fn bg_under_counts_no_child_in_its_claudes_session() {
        let r = fake_proc(&[("10", &["11 "]), ("11", &[""])]);
        fake_stat(&r, &[("10", "10"), ("11", "10")]);
        assert_eq!(bg_at(&r, "10"), BgTree::None);
    }

    /// #2838: a claude with several processes under it, an MCP server with a child of its own and
    /// a hook, all in the claude's session and none of them leading one, runs no background command,
    /// as most idle claudes read on a real box.
    #[test]
    fn bg_under_counts_none_among_several_that_lead_no_session() {
        let r = fake_proc(&[("10", &["11 12 "]), ("11", &["13 "]), ("12", &[""]), ("13", &[""])]);
        fake_stat(&r, &[("10", "9"), ("11", "9"), ("12", "9"), ("13", "9")]);
        assert_eq!(bg_at(&r, "10"), BgTree::None);
    }

    /// #2838: a child that leads its own session, as a backgrounded shell or a command monitor does,
    /// is a background command. A grandchild in a session of its own, as a browser an MCP server
    /// opens, is not Claude Code's: only the children count.
    #[test]
    fn bg_under_counts_each_child_that_leads_its_own_session() {
        let r = fake_proc(&[
            ("10", &["11 12 14 "]),
            ("11", &[""]),
            ("12", &["13 "]),
            ("13", &[""]),
            ("14", &[""]),
        ]);
        fake_stat(&r, &[("10", "9"), ("11", "11"), ("12", "9"), ("13", "13"), ("14", "14")]);
        assert_eq!(bg_at(&r, "10"), BgTree::Running(2));
    }

    /// #2838: a child that ended between the children list and its stat, gone from /proc, runs
    /// nothing, as auto mode's main case is a command that just ended.
    #[test]
    fn bg_under_counts_no_child_gone_from_proc() {
        let r = fake_proc(&[("10", &["11 12 "]), ("11", &[""])]);
        fake_stat(&r, &[("10", "9"), ("11", "11")]);
        assert_eq!(bg_at(&r, "10"), BgTree::Running(1));
    }

    /// #2838: a background command that ended, a zombie its claude has not reaped yet, runs nothing.
    #[test]
    fn bg_under_counts_no_zombie() {
        let r = fake_proc(&[("10", &["11 "]), ("11", &[""])]);
        fake_stat(&r, &[("10", "9")]);
        std::fs::write(r.join("11/stat"), "11 (sleep) Z 10 11 11 0 -1 0\n").unwrap();
        assert_eq!(bg_at(&r, "10"), BgTree::None);
    }

    /// #2838: a claude whose children cannot be read, as one gone during the read, cannot be told
    /// about, and neither can a box with no /proc.
    #[test]
    fn bg_under_cannot_tell_without_a_children_file() {
        let r = fake_proc(&[("11", &[""])]);
        assert_eq!(
            bg_at(&r, "10"),
            BgTree::CannotTell("the processes under its claude cannot be read".into())
        );
        let r = fake_proc(&[("10", &[""])]);
        std::fs::remove_dir_all(r.join("self")).unwrap();
        assert_eq!(bg_at(&r, "10"), BgTree::CannotTell("there is no /proc to read".into()));
    }

    /// #2838: a child whose stat cannot be read for another cause than its end (here a folder where
    /// the file goes), or names no session, cannot be told about.
    #[test]
    fn bg_under_cannot_tell_a_stat_it_cannot_read() {
        let r = fake_proc(&[("10", &["11 "]), ("11", &[""])]);
        fake_stat(&r, &[("10", "10")]);
        std::fs::create_dir(r.join("11/stat")).unwrap();
        let why = "the stat of process 11 under its claude cannot be read";
        assert_eq!(bg_at(&r, "10"), BgTree::CannotTell(why.into()));
        let r = fake_proc(&[("10", &["11 "]), ("11", &[""])]);
        std::fs::write(r.join("11/stat"), "11 (x) S").unwrap();
        let why = "the stat of process 11 under its claude names no session";
        assert_eq!(bg_at(&r, "10"), BgTree::CannotTell(why.into()));
    }

    #[test]
    fn proc_tree_reaches_a_grandchild() {
        let r = fake_proc(&[("10", &["11 12 "]), ("11", &["13 "]), ("12", &[""]), ("13", &[""])]);
        let mut got = pids(&r, "10").unwrap();
        got.sort();
        assert_eq!(got, ["10", "11", "12", "13"]);
    }

    #[test]
    fn proc_tree_reaches_the_children_of_every_thread() {
        let r = fake_proc(&[("10", &["11 ", "12 "]), ("11", &[""]), ("12", &[""])]);
        let mut got = pids(&r, "10").unwrap();
        got.sort();
        assert_eq!(got, ["10", "11", "12"]);
    }

    #[test]
    fn proc_tree_orders_like_tree() {
        let r = fake_proc(&[
            ("10", &["11 12 "]),
            ("11", &["13 14 "]),
            ("12", &[""]),
            ("13", &[""]),
            ("14", &[""]),
        ]);
        let mut t = Procs::default();
        t.kids.insert("10".into(), vec!["11".into(), "12".into()]);
        t.kids.insert("11".into(), vec!["13".into(), "14".into()]);
        assert_eq!(pids(&r, "10").unwrap(), tree("10", &t));
    }

    #[test]
    fn proc_tree_lists_siblings_by_pid_as_ps_does() {
        let r = fake_proc(&[("10", &["13 11 12 "]), ("11", &[""]), ("12", &[""]), ("13", &[""])]);
        let mut t = Procs::default();
        t.kids.insert("10".into(), vec!["11".into(), "12".into(), "13".into()]);
        assert_eq!(pids(&r, "10").unwrap(), tree("10", &t));
    }

    #[test]
    fn proc_tree_survives_a_cycle() {
        let r = fake_proc(&[("10", &["11 "]), ("11", &["10 "])]);
        assert_eq!(pids(&r, "10").unwrap(), ["10", "11"]);
    }

    #[test]
    fn proc_tree_stops_at_the_depth_cap() {
        let chain: Vec<(String, String)> = (0..MAX_DEPTH + 3).map(|i| ((10 + i).to_string(), format!("{} ", 11 + i))).collect();
        let kids: Vec<(&str, Vec<&str>)> = chain.iter().map(|(p, c)| (p.as_str(), vec![c.as_str()])).collect();
        let kids: Vec<(&str, &[&str])> = kids.iter().map(|(p, c)| (*p, c.as_slice())).collect();
        let r = fake_proc(&kids);
        assert_eq!(pids(&r, "10").unwrap().len(), MAX_DEPTH + 1);
    }

    #[test]
    fn proc_tree_is_none_without_a_children_file() {
        let r = fake_proc(&[("10", &["11 "])]);
        std::fs::create_dir_all(r.join("11/task/11")).unwrap();
        assert_eq!(pids(&r, "10"), None);
    }

    #[test]
    fn proc_tree_is_none_when_the_pane_pid_is_gone() {
        assert_eq!(pids(&fake_proc(&[]), "10"), None);
    }

    #[test]
    fn proc_tree_is_none_without_a_proc() {
        assert_eq!(proc_tree(std::path::Path::new("/nonexistent-proc"), "1"), None);
    }

    #[test]
    fn comm_norm_matches_what_procs_stored() {
        for (raw, want) in [
            ("claude", "claude"),
            ("-Bash", "bash"),
            ("/usr/bin/Node", "node"),
            ("2.1.318", "2.1.318"),
            ("a  b", "a b"),
        ] {
            assert_eq!(comm_norm(raw), want, "{raw}");
        }
        // agentish("claude") reads the tmux agent list, so only the pure half is pinned here
        assert!(version_shaped(&comm_norm("2.1.318\n")) && !version_shaped(&comm_norm("bash\n")));
    }

    /// #2711: a pane runs an agent when the glob field read 1, or its command is version-shaped
    /// after the leading dashes and the path go, whatever the glob read.
    #[test]
    fn a_pane_runs_an_agent_by_its_glob_field_or_a_version_shaped_command() {
        for (glob, cmd, want) in [
            ("1", "claude", true),
            ("1", "bash", true),
            ("0", "2.1.246", true),
            ("0", "-/opt/c/2_1_246", true),
            ("", "2.1.246", true),
            ("0", "claude", false),
            ("", "claude", false),
            ("0", "2.1", false),
            ("0", "v2.1.246", false),
        ] {
            assert_eq!(runs_agent(glob, cmd), want, "{glob:?} {cmd:?}");
        }
        assert!(no_agent().contains(GLOB_FIELD));
    }

    /// #508: an `@cockpit_agents` entry matches the command in any case, both sides folded.
    #[test]
    fn glob_entries_match_in_any_case() {
        let g = "|Cursor|OpenCode|claude|";
        for (cmd, want) in [
            ("cursor", true),   // a leading capital in the entry
            ("opencode", true), // a mixed-case entry
            ("OPENCODE", true),
            ("CLAUDE", true), // an upper-case command, a lower-case entry
            ("open", false),  // a part of an entry is not one
            ("bash", false),
            ("", false),
        ] {
            assert_eq!(glob_has(g, cmd), want, "{cmd:?}");
        }
        assert!(!glob_has("", "claude"), "an empty glob holds nothing");
    }

    /// #508: a hand-set glob reads as tmux reads it, `#{m/i:*|cmd|*,glob}`. Each `want` is
    /// what a private tmux 3.8 printed for that pair under a UTF-8 locale.
    #[test]
    fn glob_matches_as_tmux_m_i_does() {
        let rows = [
            ("claude", "claude", false),      // no bars: no entry
            ("claude|codex", "codex", false), // the last entry needs its closing bar
            ("|claude", "claude", false),
            ("||claude|", "claude", true), // an empty entry is harmless
            ("|über|", "ÜBER", true),      // non-ASCII folds too
            ("|ǆ|", "ǅ", true),            // a title-case letter
        ];
        // every row that differs, so one red run names them all
        let wrong: Vec<_> = rows.iter().filter(|(g, c, w)| glob_has(g, c) != *w).collect();
        assert!(wrong.is_empty(), "differs from tmux: {wrong:?}");
    }

    /// Kills the child on drop, so a failed assert cannot leave it running.
    struct Reap(std::process::Child);
    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = Command::new("pkill").args(["-KILL", "-P", &self.0.id().to_string()]).status();
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// How often `lineage_on_the_real_proc_matches_ps` looks for the child.
    const LINEAGE_POLLS: usize = 300;

    /// A child named past 15 chars: the walk and `ps` agree on pids and on the
    /// truncated name.
    #[test]
    fn lineage_on_the_real_proc_matches_ps() {
        let dir = std::env::temp_dir().join(format!("cockpit-lin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let py = Command::new("sh").args(["-c", "command -v python3"]).output().unwrap().stdout;
        let long = dir.join("claude-with-a-very-long-name");
        std::os::unix::fs::symlink(String::from_utf8(py).unwrap().trim(), &long).unwrap();
        // The path is the shell's `$0`, quoted, never part of the script: a
        // space in TMPDIR once split it, and the shell exited at once (#911).
        let cmd = "\"$0\" -c 'import time; time.sleep(30)' & wait";
        let sh = Reap(Command::new("sh").arg("-c").arg(cmd).arg(&long).spawn().unwrap());
        let pid = sh.0.id().to_string();
        // Polled to a count, 3 s of pauses at most: a child that never shows
        // fails the test, where an unbounded loop hung it (#911).
        let mut t = procs();
        for _ in 0..LINEAGE_POLLS {
            if tree(&pid, &t).len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            t = procs();
        }
        let seen = tree(&pid, &t);
        let want: Vec<_> = seen.iter().map(|p| (p.clone(), t.comm[p].clone())).collect();
        let got = lineage(&pid, &mut None);
        // read first, removed before any assert: a red run leaves no directory
        let _ = std::fs::remove_dir_all(&dir);
        assert!(seen.len() >= 2, "sh {pid} showed no child in {LINEAGE_POLLS} polls: {seen:?}");
        assert_eq!(got, want);
        assert_eq!(want[1].1.len(), 15);
    }

    #[test]
    fn split_tmux_argv_unset_is_tmux_as_a_utf8_client() {
        assert_eq!(split_tmux_argv(None), ["tmux", "-u"]);
    }

    #[test]
    fn split_tmux_argv_splits_a_socket_flag_into_words() {
        assert_eq!(split_tmux_argv(Some("tmux -L sock")), ["tmux", "-L", "sock", "-u"]);
    }

    /// A blank COCKPIT_TMUX names no program, so `tmux()` fails to spawn and
    /// reaches no server. It must not fall back to plain `tmux` (#757 row 21).
    #[test]
    fn split_tmux_argv_blank_names_no_program() {
        for blank in ["", " ", " \t", "\n"] {
            assert!(split_tmux_argv(Some(blank)).is_empty(), "{blank:?}");
        }
    }

    /// The other half of a blank COCKPIT_TMUX: `tmux()` on an empty argv spawns
    /// nothing and returns `None`, never plain `tmux` (#757 row 21). The control
    /// runs `echo`, not tmux, so it needs no tmux installed and reaches no server.
    #[test]
    fn tmux_on_an_empty_argv_spawns_nothing() {
        assert_eq!(tmux_on(&[], &["-V"]), Err(TmuxError::Unreachable));
        assert_eq!(tmux_on(&["echo".to_string()], &["-V"]).as_deref(), Ok("-V\n"));
    }

    /// Pins the limit docs/reference/options.md's COCKPIT_TMUX row states (#757 row 20).
    /// Delete or flip this test when a quoting syntax lands.
    #[test]
    fn known_limit_a_spaced_path_is_split_delete_when_quoting_lands() {
        assert_eq!(split_tmux_argv(Some("/opt/my tmux/tmux")), ["/opt/my", "tmux/tmux", "-u"]);
    }

    /// The same limit: quotes are not a syntax, so they stay in the words.
    #[test]
    fn known_limit_quotes_do_not_group_words_delete_when_quoting_lands() {
        let got = split_tmux_argv(Some("\"/opt/my tmux/tmux\""));
        assert_eq!(got, ["\"/opt/my", "tmux/tmux\"", "-u"]);
    }

    /// #1575: a pane's row carries the session it publishes, Field::Sess, empty for the sentinel.
    #[test]
    fn pane_dir_carries_the_session_the_pane_publishes() {
        let dir = std::env::temp_dir().display().to_string();
        let mut f = ["-"; FIELDS_N];
        // a hooks' pane whose declared folder holds: an agent's by @panestate, with no tree walked,
        // and its transcript looked for under no root
        let uuid = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
        (
            f[Field::Id.i()],
            f[Field::State.i()],
            f[Field::Sess.i()],
            f[Field::Path.i()],
            f[Field::Dir.i()],
            f[Field::Cwd.i()],
        ) = ("%5", "idle", uuid, "/no/cwd", dir.as_str(), "");
        let want = PaneDir {
            id: "%5".into(),
            agent: true,
            dir: dir.clone(),
            session: uuid.into(),
            label: None,
        };
        // the label is row_label's, whose rows are below
        assert_eq!(pane_dir(&f, &[], &mut None).map(|p| PaneDir { label: None, ..p }), Some(want));
        f[Field::Sess.i()] = "-";
        assert_eq!(pane_dir(&f, &[], &mut None).map(|p| p.session), Some(String::new()));
        assert_eq!(pane_dir(&f[..FIELDS_N - 1], &[], &mut None), None);
    }

    /// #2683: a row's label names a pane that is no agent's by its session:window, its role and its
    /// window's name, an agent's by its own name, and is none while the agent list is unread.
    #[test]
    fn row_label_names_the_pane_by_its_row_and_none_while_the_agent_list_is_unread() {
        let mut f = ["-"; FIELDS_N];
        (f[Field::Wher.i()], f[Field::Name.i()], f[Field::Role.i()]) = ("t:1", "w\tx", "lead");
        let window = Label {
            wher: "t:1".into(),
            role: "lead".into(),
            title: "w x".into(),
        };
        assert_eq!(row_label(&f, None, Ok(())), Ok(window));
        let agent = Pane {
            wher: "t:1".into(),
            agent_name: "fixer".into(),
            name: "w".into(),
            ..Default::default()
        };
        assert_eq!(row_label(&f, Some(&agent), Ok(())).map(|l| l.title), Ok("fixer".into()));
        assert_eq!(row_label(&f, Some(&agent), Err("unread")), Err(NoLabel::ListUnread));
        assert_eq!(row_label(&f, None, Err("unread")), Err(NoLabel::ListUnread));
    }

    /// #1691: a layout save's row. The session and window off Field::Wher, the window's name and
    /// layout, the pane's index (Field::PaneIndex), the name as the board cleans it; the folder
    /// only whole (mark Field::PathOdd), the config dir only as the hooks recorded it for the
    /// pane's session (a session id, Field::Sess, and not @cockpit_cfg_unseen, Field::CfgUnseen),
    /// whatever @panestate (Field::State) says (#2003); the folder the session started in
    /// (Field::ResumeDir), none when empty; what runs by the window kind, ssh alone of its ssh-like
    /// ones.
    #[test]
    fn layout_pane_reads_each_field_and_keeps_only_what_the_row_carries_whole() {
        let mut f = ["-"; FIELDS_N];
        (
            f[Field::Id.i()],
            f[Field::Wher.i()],
            f[Field::Name.i()],
            f[Field::Cmd.i()],
            f[Field::Path.i()],
            f[Field::Pid.i()],
        ) = ("%7", "dev:3", "api", "zsh", "/w", "999999999");
        (
            f[Field::Role.i()],
            f[Field::Cfg.i()],
            f[Field::CfgUnseen.i()],
            f[Field::PaneIndex.i()],
            f[Field::Layout.i()],
            f[Field::PathOdd.i()],
            f[Field::AutoRename.i()],
            f[Field::ResumeDir.i()],
        ) = (" lead\u{7} ", "/c", "", "2", "lay", "0", "1", "/s");
        let p = layout_pane(&f, &mut None).unwrap();
        assert!(p.auto_name, "tmux names the window");
        let place = (p.session.as_str(), p.window, p.window_name.as_str(), p.pane, p.layout.as_str());
        assert_eq!(place, ("dev", 3, "api", 2, "lay"));
        assert_eq!((p.cwd.as_deref(), p.role.as_str(), &p.runs), (Some("/w"), "lead", &Runs::Other));
        assert_eq!(p.resume_dir.as_deref(), Some("/s"));
        f[Field::ResumeDir.i()] = "";
        assert_eq!(layout_pane(&f, &mut None).unwrap().resume_dir, None, "no start folder recorded");
        let cfg = |f: &[&str]| layout_pane(f, &mut None).unwrap().cfg;
        assert_eq!(cfg(&f), None, "no session id");
        f[Field::State.i()] = "idle";
        assert_eq!(cfg(&f), None, "no session id, though @panestate is set");
        f[Field::Sess.i()] = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
        assert_eq!(cfg(&f).as_deref(), Some("/c"));
        // #2003: agent-state unsets @panestate while the session lives on, and the dir stays
        f[Field::State.i()] = "-";
        assert_eq!(cfg(&f).as_deref(), Some("/c"), "@panestate unset");
        f[Field::CfgUnseen.i()] = "1";
        assert_eq!(cfg(&f), None, "marked unseen");
        (f[Field::State.i()], f[Field::Cfg.i()], f[Field::CfgUnseen.i()]) = ("idle", "", "");
        assert_eq!(cfg(&f).as_deref(), Some(""), "the default dir");
        f[Field::CfgUnseen.i()] = "1";
        assert_eq!(cfg(&f), None, "marked unseen, @panestate set");
        f[Field::Path.i()] = "";
        assert_eq!(layout_pane(&f, &mut None).unwrap().cwd, None, "#2689: a folder tmux could not read");
        f[Field::Path.i()] = "/w";
        f[Field::PathOdd.i()] = "1";
        assert_eq!(layout_pane(&f, &mut None).unwrap().cwd, None, "a folder the read spaced");
        // no /proc/999999999: no argv to read
        f[Field::Cmd.i()] = "claude";
        assert_eq!(layout_pane(&f, &mut None).unwrap().runs, Runs::Claude(None));
        f[Field::Cmd.i()] = "ssh";
        assert_eq!(layout_pane(&f, &mut None).unwrap().runs, Runs::Ssh(None));
        // the panel's other ssh-like commands are no ssh to a save (#1691)
        for other in ["mosh-client", "autossh", "coder"] {
            f[Field::Cmd.i()] = other;
            assert_eq!(layout_pane(&f, &mut None).unwrap().runs, Runs::Other, "{other}");
        }
        f[Field::AutoRename.i()] = "0";
        assert!(!layout_pane(&f, &mut None).unwrap().auto_name, "a name set by hand");
        f[Field::AutoRename.i()] = "-";
        assert_eq!(layout_pane(&f, &mut None), None, "no flag of tmux's");
        f[Field::AutoRename.i()] = "1";
        assert_eq!(layout_pane(&f[..FIELDS_N - 1], &mut None), None);
        let mut more = f.to_vec();
        more.push("-");
        assert_eq!(layout_pane(&more, &mut None), None, "a field more moves every later one");
        f[Field::PaneIndex.i()] = "x";
        assert_eq!(layout_pane(&f, &mut None), None, "no pane index");
        (f[Field::PaneIndex.i()], f[Field::Id.i()]) = ("2", "7");
        assert_eq!(layout_pane(&f, &mut None), None, "no pane id");
    }

    /// #1996: the hooks' mark names its cause, `1` for the env scrub and `bad` for a control
    /// character, and each says the dir is not known.
    #[test]
    fn cfg_unseen_reads_each_cause() {
        assert!(cfg_unseen("1") && cfg_unseen("bad"));
        assert!(!cfg_unseen(""));
    }

    /// #2039: the dir is the session's only for a session id, the hooks' lowercase UUID. A
    /// `@cockpit_session` set by hand to anything else holds no session, so the layout save and the
    /// board's `o` get no dir for it.
    #[test]
    fn session_cfg_gives_a_dir_for_a_session_id_alone() {
        let id = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
        assert_eq!(session_cfg(id, "", "/c"), Some("/c"));
        for not in ["s1", "x", "3F2A9C0D-1E4B-4A67-8C9D-0E1F2A3B4C5D"] {
            assert_eq!(session_cfg(not, "", "/c"), None, "{not:?}");
        }
    }

    /// #2673: the restart auto mode sends runs only on a whole `0` of the draft mark that names the
    /// pane's claude, while that claude's turn is over, its arguments quoted for tmux's parse of the
    /// branch: a `;` bare, a `\;` as the `;` tmux read it as, a `'` kept, and a `#` left for the
    /// command's own read, as the branch expands no format. Its other branch prints LEFT.
    #[test]
    fn the_draft_gate_runs_the_restart_on_a_whole_0_alone() {
        let args = [
            "respawn-pane",
            "-k",
            "-t",
            "%5",
            "-c",
            "/w/a##b'c\\;",
            "run it",
            ";",
            "set-option",
            "-pqu",
            "-t",
            "%5",
            DRAFT,
        ]
        .map(String::from);
        let want = [
            "if-shell",
            "-F",
            "-t",
            "%5",
            "#{?#{&&:#{&&:#{@cockpit_claude_pid},#{==:#{@cockpit_draft},0 #{@cockpit_claude_pid}}},#{m/r:^(done|error)$,#{@panestate}}},1,0}",
            "'respawn-pane' '-k' '-t' '%5' '-c' '/w/a##b'\\''c;' 'run it' ; 'set-option' '-pqu' '-t' '%5' '@cockpit_draft'",
            "display-message -p -l cockpit-draft-left",
        ]
        .map(String::from);
        assert_eq!(when_no_draft("%5", &args, None), Some(want.to_vec()));
        assert!(CLAUDE_RECORD.contains(&DRAFT) && MOD_RECORD.contains(&DRAFT) && !BILL.contains(&DRAFT));
    }

    /// #2673: a hand restart's gate wants the `@panestate` the switch read, an unset one and a cut
    /// turn's `running` included, in place of auto mode's done or error. A state no hook writes
    /// gives no call.
    #[test]
    fn the_hand_gate_wants_the_state_the_switch_read() {
        let args = ["respawn-pane".to_string()];
        let mine = "#{&&:#{@cockpit_claude_pid},#{==:#{@cockpit_draft},0 #{@cockpit_claude_pid}}}";
        for (state, over) in [("", "#{==:#{@panestate},}"), ("running", "#{==:#{@panestate},running}")] {
            let got = when_no_draft("%5", &args, Some(state)).expect("a state the format holds");
            assert_eq!(got[4], format!("#{{?#{{&&:{mine},{over}}},1,0}}"), "{state:?}");
        }
        for odd in ["a,b", "x}", "#{e}", "Done", "idle"] {
            assert_eq!(when_no_draft("%5", &args, Some(odd)), None, "{odd:?}");
        }
    }

    /// #2673: the draft mark reads empty only as a `0` that names the pane's claude, typed as any
    /// `1`, another claude's as a `0` that names another or none, and unknown when unset or odd.
    #[test]
    fn draft_of_reads_the_mark_against_the_panes_claude() {
        for (mark, claude, want) in [
            ("0 4:5", "4:5", Draft::Empty),
            ("1 4:5", "4:5", Draft::Typed),
            ("1 4:6", "4:5", Draft::Typed),
            ("0 4:6", "4:5", Draft::Other),
            ("0 4:5", "", Draft::Other),
            ("0 ", "", Draft::Other),
            ("", "4:5", Draft::Unknown),
            ("0", "4:5", Draft::Unknown),
            ("x 4:5", "4:5", Draft::Unknown),
        ] {
            assert_eq!(draft_of(mark, claude), want, "{mark:?} {claude:?}");
        }
    }

    /// #2673: a spent mark shows only as auto mode writes it and before its window's end: the end
    /// in digits alone, the claude as a pid and a start in digits. A restart forgets it with the
    /// claude, and it is not the account mod's.
    #[test]
    fn a_spent_mark_shows_only_as_written_and_before_its_end() {
        assert!(spent_live("1000 4:5", 999));
        for (raw, now) in [
            ("1000 4:5", 1000),
            ("+1000 4:5", 999),
            ("1e3 4:5", 999),
            ("1000.0 4:5", 999),
            (" 1000 4:5", 999),
            ("1000  4:5", 999),
            ("1000 4", 999),
            ("1000 4:", 999),
            ("1000 :5", 999),
            ("1000 4:5x", 999),
            ("1000 a:5", 999),
            ("1000 4:5 x", 999),
            ("", 999),
        ] {
            assert!(!spent_live(raw, now), "{raw:?} at {now}");
        }
        assert!(CLAUDE_RECORD.contains(&SPENT) && !MOD_RECORD.contains(&SPENT));
    }

    /// #2673: the board's read of the spent mark tests it with the one compare the retry tests
    /// (SPENT_MINE), and that compare reads SPENT.
    #[test]
    fn the_spent_compare_is_one_text_that_reads_the_spent_mark() {
        assert!(SPENT_MINE.contains(&format!("#{{{SPENT}}}")));
        assert!(FIELDS.contains(&format!("#{{?{SPENT_MINE},")));
    }

    /// #1604: `f` as tmux reads it once [`forget_claude`] has unset [`CLAUDE_RECORD`]: each FIELDS
    /// field that reads one of those options reads as unset, `-` where the field gives that.
    fn forgotten(f: &[&str]) -> Vec<String> {
        let fields: Vec<&str> = FIELDS.split("\u{1f}#").collect();
        assert_eq!((fields.len(), f.len()), (FIELDS_N, FIELDS_N));
        let unset = |field: &str| {
            if field.trim_start_matches('#').starts_with("{?#{@") {
                "-"
            } else {
                ""
            }
        };
        f.iter()
            .zip(fields)
            .map(|(&v, field)| {
                let gone = CLAUDE_RECORD.iter().any(|o| field.contains(&format!("{{{o}}}")));
                if gone { unset(field) } else { v }.to_string()
            })
            .collect()
    }

    /// #1604: a pane whose claude `accounts switch` restarted, between the switch and the new
    /// claude's first hook. The layout save records no config dir for it, where the old session's
    /// id would give the old dir, or Claude Code's default for an unset one. The tile names no
    /// account, where the old state would name one.
    #[test]
    fn a_restarted_pane_names_no_account_and_saves_no_dir_until_its_hooks_run() {
        let id = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
        let listed = vec![("main".to_string(), std::path::PathBuf::from("/h/.claude"))];
        let mut f = vec![""; FIELDS_N];
        (f[Field::Cmd.i()], f[Field::State.i()], f[Field::Sess.i()], f[Field::Cfg.i()]) = ("claude", "done", id, "/h/.claude-2");
        let after = forgotten(&f);
        let after: Vec<&str> = after.iter().map(String::as_str).collect();
        assert_eq!(
            session_cfg(f[Field::Sess.i()], f[Field::CfgUnseen.i()], f[Field::Cfg.i()]),
            Some("/h/.claude-2"),
            "the old session's dir"
        );
        assert_eq!(
            session_cfg(after[Field::Sess.i()], after[Field::CfgUnseen.i()], after[Field::Cfg.i()]),
            None,
            "no dir once forgotten"
        );
        f[Field::CfgUnseen.i()] = "1";
        assert_eq!(
            account_of(&f, &listed).as_deref(),
            Some(accounts::UNSEEN),
            "the old state names one"
        );
        let after = forgotten(&f);
        let after: Vec<&str> = after.iter().map(String::as_str).collect();
        assert_eq!(account_of(&after, &listed), None, "none once forgotten");
    }

    /// #1817: a pane whose bill names an account is named by the bill, the account that pays, and
    /// its login stays what its hooks saw. Once forgotten, the bill goes with the claude.
    #[test]
    fn a_bill_names_the_account_that_pays() {
        let listed = vec![
            ("main".to_string(), std::path::PathBuf::from("/h/.claude")),
            ("2".to_string(), "/h/.claude-2".into()),
        ];
        let mut f = vec!["-"; FIELDS_N];
        (f[Field::Cmd.i()], f[Field::State.i()], f[Field::CfgUnseen.i()]) = ("claude", "done", "1");
        assert_eq!(account_of(&f, &listed).as_deref(), Some(accounts::UNSEEN), "no bill: the login");
        f[Field::Bill.i()] = "2";
        assert_eq!(account_of(&f, &listed).as_deref(), Some("2"), "the bill");
        assert_eq!(login_of(&f, &listed).as_deref(), Some(accounts::UNSEEN), "the login stays");
        let after = forgotten(&f);
        assert_eq!(after[Field::Bill.i()], "", "the bill is forgotten with the claude");
    }

    /// #1817: a bill that names no account names none, as the board cannot tell which one pays.
    #[test]
    fn a_bill_that_names_no_account_names_none() {
        let listed = vec![("main".to_string(), std::path::PathBuf::from("/h/.claude"))];
        assert_eq!(billed("main".into(), "", &listed).as_deref(), Some("main"));
        assert_eq!(billed("main".into(), "9", &listed), None);
    }

    /// #1691: an argv is Claude Code's only when the job's comm is, by Claude Code's own rule. It is
    /// kept whole, an empty last argument included. One that is cut, that changed while the comm
    /// was read, that names no program, or whose second word is empty, as a title leaves it, is
    /// not read, and never an empty list.
    #[test]
    fn a_claude_argv_is_whole_read_the_same_twice_and_under_claudes_own_name() {
        let line = "claude\0--tools\0\0";
        let argv = Some(["claude", "--tools", ""].map(String::from).to_vec());
        for comm in ["claude\n", "2.1.318\n"] {
            assert_eq!(claude_argv_of(line, comm, line), argv, "{comm:?}");
        }
        for comm in ["codex\n", "sleep\n", ""] {
            assert_eq!(claude_argv_of(line, comm, line), None, "{comm:?}");
        }
        assert_eq!(claude_argv_of(line, "claude\n", "claude\0"), None, "another argv after the comm");
        for none in ["", "\0", "\0--add-dir\0/d\0"] {
            assert_eq!(claude_argv_of(none, "claude\n", none), None, "{none:?}");
        }
        for titled in ["claude\0\0", "claude\0\0\0\0", "claude\0\0--add-dir\0/d\0"] {
            assert_eq!(claude_argv_of(titled, "claude\n", titled), None, "{titled:?}");
        }
        let bare = Some(vec!["claude".to_string()]);
        assert_eq!(claude_argv_of("claude\0", "claude\n", "claude\0"), bare, "no arguments");
        let later = "claude\0--tools\0\0--add-dir\0/d\0";
        let argv = Some(["claude", "--tools", "", "--add-dir", "/d"].map(String::from).to_vec());
        assert_eq!(claude_argv_of(later, "claude\n", later), argv);
        let long = |n: usize| format!("claude\0{}\0", "x".repeat(n - 8));
        let max = CMDLINE_MAX as usize;
        assert_eq!(claude_argv_of(&long(max), "claude\n", &long(max)), None, "cut");
        assert!(claude_argv_of(&long(max - 1), "claude\n", &long(max - 1)).is_some());
    }

    /// #1691: the cmdline is read before the comm and again after it. One that changed in between
    /// is no argv, whichever of the two has the flags, and neither is one with a read that failed.
    #[test]
    fn a_claude_argv_that_changes_around_the_comm_is_not_read() {
        let read = |files: [Option<&str>; 3]| {
            let (mut files, mut names) = (files.into_iter(), Vec::new());
            let argv = claude_argv_by(|name, _| {
                names.push(name.to_string());
                files.next().flatten().map(String::from)
            });
            (argv, names.join(" "))
        };
        let (with, without, comm) = (Some("claude\0--add-dir\0/d\0"), Some("claude\0"), Some("2.1.318\n"));
        let argv = ["claude", "--add-dir", "/d"].map(String::from).to_vec();
        let all = "cmdline comm cmdline".to_string();
        assert_eq!(read([with, comm, with]), (Some(argv), all.clone()));
        assert_eq!(read([with, comm, without]), (None, all.clone()));
        assert_eq!(read([without, comm, with]), (None, all.clone()));
        assert_eq!(read([with, comm, None]), (None, all));
        assert_eq!(read([with, None, with]), (None, "cmdline comm".to_string()));
        assert_eq!(read([None, comm, with]), (None, "cmdline".to_string()));
    }

    /// #1691: each of the two cmdline reads is given the limit by which a cut argv is told. With
    /// a smaller one, a long argv would be cut the same way twice, count as whole and lose its
    /// later flags with no reason (#1797).
    #[test]
    fn each_cmdline_read_of_a_claude_argv_is_given_the_whole_limit() {
        let mut limits = Vec::new();
        let argv = claude_argv_by(|name, max| {
            limits.push((name.to_string(), max));
            Some(if name == "comm" { "claude\n" } else { "claude\0" }.to_string())
        });
        assert_eq!(argv, Some(vec!["claude".to_string()]));
        let want = [("cmdline", CMDLINE_MAX), ("comm", 4096), ("cmdline", CMDLINE_MAX)];
        assert_eq!(limits, want.map(|(name, max)| (name.to_string(), max)));
    }

    /// #2169: a wrapper's note names the variables it gave its claude, new or changed, sorted, and
    /// never a value, and leaves out what a shell sets for each child itself. A name or an
    /// environment that cannot be read, or may be cut, is an error, never an empty list.
    #[test]
    fn a_wrapper_names_the_env_it_set_and_never_a_value() {
        let env = |vs: &[&str]| Some(vs.iter().flat_map(|v| [v.as_bytes(), &b"\0"[..]].concat()).collect::<Vec<u8>>());
        let job = env(&["HOME=/h", "MODEL=a", "PWD=/a", "SHLVL=1"]);
        let claude = env(&[
            "HOME=/h",
            "MODEL=b",
            "ZZ_KEY=zz2169secret",
            "BASE=x",
            "PWD=/b",
            "SHLVL=2",
            "_=/bin/claude",
        ]);
        let w = wrapper_by(Some("wrap-env\n".into()), job.clone(), claude.clone()).unwrap();
        let names = ["BASE", "MODEL", "ZZ_KEY"].map(String::from).to_vec();
        assert_eq!(
            w,
            Wrapper {
                name: "wrap-env".into(),
                env: names
            }
        );
        assert!(!format!("{w:?}").contains("zz2169secret"));
        let (no_name, no_env) = (
            Err("its name could not be read".into()),
            Err("its environment could not be read".into()),
        );
        assert_eq!(wrapper_by(None, job.clone(), claude.clone()), no_name);
        assert_eq!(wrapper_by(Some("\n".into()), job.clone(), claude.clone()), no_name);
        assert_eq!(wrapper_by(Some("w".into()), None, claude.clone()), no_env);
        assert_eq!(wrapper_by(Some("w".into()), job, Some(vec![b'A'; CMDLINE_MAX as usize])), no_env);
    }

    /// #2512: a claude its shell started is told by the same diff as a wrapper's, which leaves out
    /// TERM, as tmux sets it in each new pane. No foreground job, or a shell environment that may
    /// be cut, is an error, never an empty list.
    #[test]
    fn a_shell_claude_is_told_by_the_wrappers_diff_and_an_unread_shell_is_an_error() {
        let env = |vs: &[&str]| Some(vs.iter().flat_map(|v| [v.as_bytes(), &b"\0"[..]].concat()).collect::<Vec<u8>>());
        let shell = env(&["TERM=screen", "SHLVL=1", "A=1", "HOME=/h"]);
        let claude = env(&["TERM=xterm", "SHLVL=2", "_=/bin/claude", "A=2", "B=x", "HOME=/h"]);
        let lost: Result<Vec<String>, String> = Ok(["A", "B"].map(String::from).to_vec());
        assert_eq!(env_lost(shell, claude.clone()), lost, "TERM left out");
        let no_env: Result<Vec<String>, String> = Err("its environment could not be read".into());
        assert_eq!(env_lost(Some(vec![b'A'; CMDLINE_MAX as usize]), claude), no_env);
        assert_eq!(shell_env_of("1", None), Err("no foreground job".into()));
    }

    /// #1691: a row the read shifted is left out and counted once. A row a \n split ends without
    /// its end, so [`pane_listing`] reads the listing again and never hands it here (#2718).
    #[test]
    fn layout_rows_count_each_pane_whose_row_does_not_parse_once() {
        let mut f = ["-"; FIELDS_N];
        (
            f[Field::Id.i()],
            f[Field::Wher.i()],
            f[Field::Name.i()],
            f[Field::Cmd.i()],
            f[Field::Path.i()],
            f[Field::Pid.i()],
        ) = ("%7", "dev:3", "api", "zsh", "/w", "999999999");
        (
            f[Field::PaneIndex.i()],
            f[Field::Layout.i()],
            f[Field::PathOdd.i()],
            f[Field::AutoRename.i()],
        ) = ("2", "lay", "0", "1");
        let good = f.join("\u{1f}");
        // a command holding a \037 adds a field
        let shifted = good.replacen("%7", "%9", 1).replacen("zsh", "z\u{1f}sh", 1);
        let (panes, left_out) = layout_rows(&[good, shifted]);
        assert_eq!((panes.len(), left_out), (1, 1));
        assert_eq!(layout_rows(&[]), (vec![], 0));
    }

    /// #2374: a call that [`refuses`] turned down runs no tmux, and says so by its kind.
    #[test]
    fn a_refused_call_is_unreachable_and_runs_nothing() {
        let echo = ["echo".to_string()];
        assert_eq!(said_unless(true, &echo, &["-V"]), Err(TmuxError::Unreachable));
        assert_eq!(said_unless(false, &echo, &["-V"]).as_deref(), Ok("-V\n"));
    }

    #[test]
    fn a_failed_call_keeps_tmuxs_words() {
        let sh = |script: &str| ["sh".to_string(), "-c".to_string(), script.to_string(), "sh".to_string()];
        let said = tmux_on(&sh("echo 'no server running on /t/s' >&2; exit 1"), &[]);
        assert_eq!(said, Err(TmuxError::Failed("no server running on /t/s".into())));
        assert_eq!(tmux_on(&sh("exit 3"), &[]), Err(TmuxError::Failed("tmux exited 3".into())));
        assert_eq!(tmux_on(&["/nonexistent/tmux".to_string()], &[]), Err(TmuxError::Unreachable));
    }

    /// `tmux_on` on `c` and `args`, on a thread of its own: a wait with no end fails the test at
    /// [`TMUX_WAIT`] and a margin rather than hang it.
    fn tmux_on_bounded(c: Vec<String>, args: Vec<String>) -> Result<Result<String, TmuxError>, mpsc::RecvTimeoutError> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let _ = tx.send(tmux_on(&c, &args));
        });
        rx.recv_timeout(TMUX_WAIT + Duration::from_millis(1500))
    }

    /// #2364: a tmux that does not answer in 2 s fails the call with the words that say so, no
    /// sooner than that.
    #[test]
    fn a_tmux_silent_past_its_wait_fails_the_call() {
        let t0 = Instant::now();
        let got = tmux_on_bounded(vec!["sh".into(), "-c".into(), "exec sleep 10".into()], vec![]);
        let took = t0.elapsed();
        assert_eq!(got, Ok(Err(TmuxError::NoAnswer)), "after {took:?}");
        assert_eq!(TmuxError::NoAnswer.to_string(), "tmux did not answer in 2 s");
        assert!(took >= TMUX_WAIT, "it ended after {took:?}");
    }

    /// #2695: a write tmux did not answer says it may still land, in the caller's place too, and
    /// one tmux refused keeps tmux's words, which the caller words its own line with.
    #[test]
    fn a_late_write_may_still_land_and_a_refused_one_keeps_tmuxs_words() {
        let late = WriteError::Late("new-window".into());
        let said = "tmux did not answer new-window in 2 s; it may still do it";
        assert_eq!(late.to_string(), said);
        assert_eq!(late.refused_as(|e| format!("own words: {e}")), said);
        let refused = WriteError::Refused("no such window: @9".into());
        assert_eq!(refused.to_string(), "no such window: @9");
        assert_eq!(refused.refused_as(|e| format!("own words: {e}")), "own words: no such window: @9");
    }

    /// #2695: a write of a named option tmux did not answer names it before the late words, and
    /// one tmux refused takes the caller's own words alone.
    #[test]
    fn a_late_named_write_names_what_it_wrote_and_a_refused_one_takes_the_callers_words() {
        let late = WriteError::Late("set-option".into());
        let said = "@cockpit_x: tmux did not answer set-option in 2 s; it may still do it";
        assert_eq!(late.named_as("@cockpit_x", |e| format!("own words: {e}")), said);
        let refused = WriteError::Refused("no such pane: %9".into());
        assert_eq!(
            refused.named_as("@cockpit_x", |e| format!("own words: {e}")),
            "own words: no such pane: %9"
        );
    }

    /// #2364: the call past its wait is killed with its group: the stand-in and the sleep it
    /// started are both gone. Each pid counts as alive only while its /proc comm names what the
    /// stand-in started and it is no zombie, and only such a sleep is signalled.
    #[test]
    fn a_tmux_silent_past_its_wait_is_killed_with_its_group() {
        let f = std::env::temp_dir().join(format!("cockpit-tmuxwait-{}", std::process::id()));
        let _ = std::fs::remove_file(&f);
        let script = "echo $$ >> \"$1\"; sleep 10 & echo $! >> \"$1\"; wait";
        let c = ["sh", "-c", script, "sh"].map(String::from).to_vec();
        let got = tmux_on_bounded(c, vec![f.display().to_string()]);
        let pids = std::fs::read_to_string(&f).unwrap_or_default();
        let _ = std::fs::remove_file(&f);
        assert_eq!(got, Ok(Err(TmuxError::NoAnswer)));
        let runs_as = |pid: &str, name: &str| {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == name);
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
            comm && stat.is_ok_and(|s| s.rsplit(") ").next().is_some_and(|t| !t.starts_with('Z')))
        };
        // up to 1 s for each to go: a killed process is reaped by whoever adopted it
        let goes = |p: &str, n: &str| {
            (0..200).any(|_| {
                let live = runs_as(p, n);
                if live {
                    std::thread::sleep(Duration::from_millis(5));
                }
                !live
            })
        };
        let left: Vec<(&str, &str)> = pids.lines().zip(["sh", "sleep"]).filter(|&(p, n)| !goes(p, n)).collect();
        for &(p, n) in &left {
            if n == "sleep" && runs_as(p, n) {
                let _ = Command::new("kill").arg(p).status();
            }
        }
        assert_eq!((pids.lines().count(), left), (2, vec![]), "{pids:?}");
    }

    /// A child of [`bounded`](crate::panel::capture::bounded) given `err`: what its fd 2 is, as
    /// readlink reads it in the child, and the stderr [`ended`](crate::panel::capture::ended)
    /// hands back. The child also says "said" on its stderr.
    fn bounded_fd2(err: crate::panel::capture::ErrOut) -> (String, String) {
        use crate::panel::capture::{bounded, ended};
        let mut c = Command::new("sh");
        c.args(["-c", "readlink /proc/self/fd/2; echo said >&2"]);
        let g = bounded(c, err).expect("sh starts");
        let (st, out, said) = ended(g, Instant::now() + Duration::from_secs(10)).expect("sh ends in 10 s");
        assert!(st.success(), "{st:?}");
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (text(&out), text(&said))
    }

    #[test]
    fn a_bounded_child_given_null_has_dev_null_for_stderr() {
        let got = bounded_fd2(crate::panel::capture::ErrOut::Null);
        assert_eq!(got, ("/dev/null\n".to_string(), String::new()));
    }

    #[test]
    fn a_bounded_child_given_piped_hands_its_stderr_back() {
        let (fd2, said) = bounded_fd2(crate::panel::capture::ErrOut::Piped);
        assert!(fd2.starts_with("pipe:["), "fd 2 is {fd2:?}");
        assert_eq!(said, "said\n");
    }

    #[test]
    fn no_server_is_tmuxs_two_ways_of_saying_none() {
        assert!(no_server("no server running on /tmp/tmux-1000/default"));
        assert!(no_server("error connecting to /tmp/tmux-1000/default (No such file or directory)"));
        assert!(!no_server("error connecting to /tmp/tmux-1000/default (Permission denied)"));
        assert!(!no_server("tmux is not reachable"));
        assert!(!no_server(""));
    }

    /// #2112: [`options_and_reads`]'s answer is split at each read's key, at a line's start: the
    /// records before the first, and each answer whole, a newline in it too. A key that is not there
    /// is no answer, and a key's text inside a value, not at a line's start, splits nothing.
    #[test]
    fn a_joined_read_splits_its_answers_at_each_key() {
        let keys = ["read0".to_string(), "read1".to_string()];
        let out = "@a\u{1f}on\u{1f}1\nread0\u{1f}%5\u{1f}x\ny read1\u{1f}\nread1\u{1f}%5\u{1f}z\n";
        let (head, answers) = split_reads(out, &keys).expect("both keys");
        assert_eq!(head, "@a\u{1f}on\u{1f}1\n");
        assert_eq!(answers, ["%5\u{1f}x\ny read1\u{1f}\n", "%5\u{1f}z\n"]);
        assert_eq!(split_reads("read0\u{1f}%5\n", &keys[..1]), Some(("", vec!["%5\n".to_string()])));
        assert_eq!(split_reads("@a\u{1f}on\u{1f}1\n", &keys[..1]), None);
        assert_eq!(split_reads("@a\u{1f}on\u{1f}1\n", &[]), Some(("@a\u{1f}on\u{1f}1\n", vec![])));
    }

    /// #2414: a pane read's answer ends in its [`READ_END`], the server's pid, which comes off. A
    /// gone pane's read still has it, its own fields empty. A cut read's pid is empty, wherever the
    /// cut fell, and so is one with no `\x1f` at all: each is no answer. A newline inside the
    /// answer stays.
    #[test]
    fn a_pane_read_is_whole_only_with_its_pid_at_the_end() {
        assert_eq!(read_whole("%5\u{1f}/a\u{1f}1\u{1f}4242\n").as_deref(), Some("%5\u{1f}/a\u{1f}1\n"));
        assert_eq!(read_whole("\u{1f}\u{1f}1\u{1f}4242\n").as_deref(), Some("\u{1f}\u{1f}1\n"));
        assert_eq!(read_whole("%5\u{1f}x\ny\u{1f}4242\n").as_deref(), Some("%5\u{1f}x\ny\n"));
        assert_eq!(read_whole("\u{1f}\u{1f}1\u{1f}\n"), None);
        assert_eq!(read_whole("%5\u{1f}/a\u{1f}1\u{1f}\n"), None);
        assert_eq!(read_whole("%5\u{1f}/a\u{1f}1\u{1f}x2\n"), None);
        assert_eq!(read_whole("4242\n"), None);
    }

    /// #2119, #2608: [`global_options`]'s answer, one `show-options -g` with no name, a record for
    /// every global option, ended with the server's pid (#2596), which comes off. Out of order each
    /// asked name reads its own, a name not asked for is skipped, a name with no record is empty, and
    /// a value whose newlines became `\x1f` stays whole. A second record of an asked name is the
    /// error's line. Any line whose end is empty or missing was cut, an empty line or one of a name
    /// not asked for too, as a cut can take the name with it. An answer with no line at all is no
    /// option record when names were asked, as real tmux always prints its global options.
    #[test]
    fn global_options_reads_each_option_from_its_own_record() {
        let names = ["@a", "@b-c", "@d"];
        let got = records(
            "@d\u{1f}x\u{1f}y\u{1f}4242\nstatus\u{1f}on\u{1f}4242\n@a\u{1f}on\u{1f}4242\n",
            &names,
        );
        assert_eq!(got, Ok(vec!["on".into(), String::new(), "x\u{1f}y".into()]));
        assert_eq!(records("@a\u{1f}\u{1f}1\n", &names), Ok(vec![String::new(); 3]));
        assert_eq!(records("", &names), Err(RecordFault::Empty));
        assert_eq!(records("", &[]), Ok(vec![]));
        assert_eq!(
            records("@e\u{1f}on\u{1f}1\n@b-c\u{1f}off\u{1f}1\nstray\u{1f}1\n", &names),
            Ok(vec![String::new(), "off".into(), String::new()])
        );
        assert_eq!(
            records("@a\u{1f}on\u{1f}1\n@a\u{1f}off\u{1f}1\n", &names),
            Err(RecordFault::Stray("@a\u{1f}off\u{1f}1".into()))
        );
        let cut = Err(RecordFault::Cut);
        assert_eq!(records("@a\u{1f}on\u{1f}1\n\n@d\u{1f}x\u{1f}1\n", &names), cut);
        assert_eq!(records("\n", &names), cut);
        assert_eq!(records("@a\u{1f}on\u{1f}\n", &names), cut);
        assert_eq!(records("@a\u{1f}on\n", &names), cut);
        assert_eq!(records("@d\u{1f}x\u{1f}y\u{1f}1\n@a\u{1f}\n", &names), cut);
        assert_eq!(records("@a\u{1f}on\u{1f}1\nstatus\u{1f}on\n", &names), cut);
        assert_eq!(records("@a\u{1f}on\u{1f}1\nstray\n", &names), cut);
    }

    /// tests/fixtures/transcript-rule.tsv's cfg lines: the dir lib/claudedir.sh finds for
    /// CLAUDE_CONFIG_DIR and HOME, each unset, empty or a value. tests/run.sh runs them through
    /// claude_cfg_dir, which install.sh and bootstrap.sh call, so they and the board keep one
    /// rule (#1623).
    #[test]
    fn config_dir_for_takes_the_hooks_cases() {
        let var = |v: &'static str| match v {
            "unset" => None,
            "empty" => Some(std::ffi::OsStr::new("")),
            v => Some(std::ffi::OsStr::new(v)),
        };
        let rule = include_str!("../../tests/fixtures/transcript-rule.tsv");
        let mut n = 0;
        for l in rule.lines().filter(|l| l.starts_with("cfg\t")) {
            let f: Vec<&'static str> = l.split('\t').collect();
            let want = (f[3] != "none").then(|| std::path::PathBuf::from(f[3]));
            assert_eq!(config_dir_for(var(f[1]), var(f[2])), want, "{l}");
            n += 1;
        }
        assert!(n >= 6, "only {n} cfg cases in the table");
    }

    /// An empty `@cockpit_cfg` is the default account, found only under a home.
    #[test]
    fn an_account_dir_is_the_value_or_the_default_under_home() {
        assert_eq!(account_dir("/h/.claude-work", None), Some("/h/.claude-work".into()));
        assert_eq!(account_dir("", Some("/h")), Some("/h/.claude".into()));
        assert_eq!(account_dir("", None), None);
    }

    /// #2371, #2518: a read pass begun inside another joins it, so the inner guard's drop leaves
    /// the thread in the outer pass. A use after it is still in that pass, so an option the
    /// outer pass got no answer for is not asked again; once the outer guard drops, the thread is
    /// in no pass and a use asks tmux again.
    #[test]
    fn a_pass_inside_a_pass_ends_back_in_the_outer_one() {
        let outer = ReadPass::begin();
        let n = PASS.get();
        // the outer pass's read of it got no answer
        let k = KeptOption::new("@cockpit_test_unanswered", |_, read| read.to_string());
        k.unanswered.set(n);
        let inner = ReadPass::begin();
        drop(inner);
        assert_eq!(PASS.get(), n, "after the inner pass the outer one goes on");
        assert_eq!(k.with_value(|v| v.cloned()), None, "the outer pass's no answer");
        assert!(!k.logged.get(), "the use after the inner pass asked tmux again");
        drop(outer);
        assert_eq!(PASS.get(), 0, "outside both passes a use asks tmux again");
    }

    /// #2671: a person who gave no yes, which the rule does not read.
    const PERSON: Asker = Asker::Person {
        yes: Yes {
            text: false,
            background: false,
            dropped: false,
        },
    };

    /// #2671: a claude the hooks set no state for, as from its SessionStart to its first prompt and
    /// after Esc: no job, no task holds its turn.
    fn unstated() -> Pane {
        Pane {
            cmd: "claude".into(),
            ..Default::default()
        }
    }

    /// #2671: such a claude is asked about for a person, who may restart it after a yes, and busy for
    /// an automatic path, which takes only the hooks' done or error. A done the transcript gave, the
    /// hooks' state empty, is the same claude. A running subagent holds it for both.
    #[test]
    fn a_claude_with_no_state_is_asked_about_for_a_person_and_busy_for_auto() {
        let p = unstated();
        assert_eq!(p.busy(PERSON), Verdict::Ask(Doubt::NoState), "a person is asked");
        assert_eq!(
            p.busy(Asker::Auto),
            Verdict::Busy(Busy::NoState),
            "auto keeps the hooks' done or error alone"
        );
        let guessed = Pane {
            state: State::Done,
            state_from_transcript: true,
            ..unstated()
        };
        assert_eq!(
            guessed.busy(PERSON),
            Verdict::Ask(Doubt::NoState),
            "a person: the transcript's done"
        );
        assert_eq!(
            guessed.busy(Asker::Auto),
            Verdict::Busy(Busy::NoState),
            "auto: the transcript's done"
        );
        let subs = Pane { subs_n: 1, ..unstated() };
        assert_eq!(subs.busy(PERSON), Verdict::Busy(Busy::Subagents), "a person: its subagent runs");
        assert_eq!(
            subs.busy(Asker::Auto),
            Verdict::Busy(Busy::NoState),
            "auto: no state, subagent or not"
        );
    }

    /// #2671: the hooks' error, which leaves no count of background tasks, is asked about for a
    /// person, and frees the claude for auto, as a turn that hit its limit ends in an error.
    #[test]
    fn an_error_is_asked_about_for_a_person_and_free_for_auto() {
        let p = Pane {
            state: State::Error,
            ..unstated()
        };
        assert_eq!(p.busy(PERSON), Verdict::Ask(Doubt::Error), "a person is asked");
        assert_eq!(p.busy(Asker::Auto), Verdict::Free, "auto moves it");
    }

    /// #2671: tasks that hold the turn, `@cockpit_bg`, keep a person's claude busy whatever its
    /// state, and so does a value there that is no count. Auto keeps the hooks' done.
    #[test]
    fn background_tasks_hold_a_person_s_claude() {
        for state in [State::Unknown, State::Done, State::Error] {
            let held = Pane {
                state,
                bg: bg_of("2"),
                ..unstated()
            };
            assert_eq!(held.busy(PERSON), Verdict::Busy(Busy::BgHeld), "{state:?}: two tasks hold the turn");
            let bad = Pane {
                state,
                bg: bg_of("x"),
                ..unstated()
            };
            assert_eq!(bad.busy(PERSON), Verdict::Busy(Busy::BgBad("x".into())), "{state:?}: no count");
        }
        let done = Pane {
            state: State::Done,
            bg: bg_of("2"),
            ..unstated()
        };
        assert_eq!(done.busy(Asker::Auto), Verdict::Free, "auto: the hooks' done");
    }

    /// #2671: `@cockpit_bg` is unset when empty, held at a count above 0, as the Stop hook writes
    /// it, and anything else is kept as read.
    #[test]
    fn bg_reads_unset_a_count_or_the_value_as_read() {
        assert_eq!(bg_of(""), Count::Unset, "empty is unset");
        assert_eq!(bg_of("3"), Count::Held(3), "a count");
        for v in ["0", "x", "-1", " 2", "2.0", "4294967296"] {
            assert_eq!(bg_of(v), Count::Bad(v.into()), "no count of tasks: {v:?}");
        }
    }

    /// #2671: a pane the poller bound to a background job shows that job's session, not a claude of
    /// its own, and is busy for a person unless the hooks say done.
    #[test]
    fn a_job_viewer_with_no_state_is_busy() {
        for state in [State::Unknown, State::Error] {
            let p = Pane {
                state,
                job: "build".into(),
                ..unstated()
            };
            assert_eq!(p.busy(PERSON), Verdict::Busy(Busy::Job), "{state:?}: a job viewer");
        }
        let done = Pane {
            state: State::Done,
            job: "build".into(),
            ..unstated()
        };
        assert_eq!(done.busy(PERSON), Verdict::Free, "the hooks' done");
    }

    /// #1725, #2671: the hooks' running and waiting hold a claude alike for both askers, and their
    /// done frees it unless a subagent runs.
    #[test]
    fn the_hooks_states_hold_or_free_a_claude_alike_for_both() {
        for by in [PERSON, Asker::Auto] {
            for (state, want) in [
                (State::Running, Verdict::Busy(Busy::Running)),
                (State::NeedsInput, Verdict::Busy(Busy::Asking)),
                (State::Done, Verdict::Free),
            ] {
                let p = Pane {
                    state,
                    ..Default::default()
                };
                assert_eq!(p.busy(by), want, "{state:?} for {by:?}");
            }
            let subs = Pane {
                state: State::Done,
                subs_n: 1,
                ..Default::default()
            };
            assert_eq!(subs.busy(by), Verdict::Busy(Busy::Subagents), "a done claude's subagent for {by:?}");
        }
    }

    /// #2860: `tree`, an agent found in the pane's process tree, is what `cockpit-tui resume` asks
    /// now that it reads the layout read's panes: a claude behind a wrapper tmux names the pane by,
    /// with no @panestate, runs its session with the tree, and none without it, as `o` read it
    /// before. An agent in the tree with no claude found behind the wrapper runs none.
    #[test]
    fn a_claude_behind_a_wrapper_runs_its_session_by_the_tree() {
        let id = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
        assert!(session_runs("wrapx", "", true, true, id));
        assert!(!session_runs("wrapx", "", false, true, id));
        assert!(!session_runs("wrapx", "", true, false, id));
    }
}
