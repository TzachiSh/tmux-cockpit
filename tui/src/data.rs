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
pub mod github;
pub mod gitsafe;
pub mod info;
pub mod numbers;
pub mod pull;
pub mod sessions;
// an agent's subagents (#313)
pub mod subagents;
pub mod tasks;
pub mod transcript;
// what a tool call does, in plain words (#3281)
pub(crate) mod words;
// the one rule for a pane's work folder (#1343)
pub mod workdir;
use workdir::Candidates;

use crate::panel::capture::is_shell;
use crate::refused::Refused;
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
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
    said_unless(refuses(&argv), &argv, args, Stdio::null())
}

/// [`tmux_on`] on `argv`, or [`TmuxError::Unreachable`] when [`refuses`] turned it down
/// (`refused`), so no tmux runs.
fn said_unless(refused: bool, argv: &[String], args: &[&str], input: Stdio) -> Result<String, TmuxError> {
    if refused {
        return Err(TmuxError::Unreachable);
    }
    tmux_on(argv, args, input)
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

/// The window options and the server option that [`every_global`] reads too, each with its flags. Each is asked by its name, as the list of all of them can
/// hold a user option that `-g` has with another value. With `-q`, a name that tmux's time limit cut prints
/// nothing and fails nothing, so [`every_global`] finds it missing and the read is made again.
const OTHER_OPTIONS: [(&str, &str); 3] = [("-gwq", "automatic-rename"), ("-gwq", "automatic-rename-format"), ("-sq", "theme")];

/// Every global tmux option that is set, by name, with its value: [`global_options`]'s read with no names, and
/// [`OTHER_OPTIONS`].
pub(crate) fn every_global() -> Result<Vec<(String, String)>, String> {
    let format = format!("{}{READ_END}", option_record("#{option_name}"));
    let parse = |out: &str| {
        let line = |l: &str| unended(l)?.split_once('\u{1f}').map(|(n, v)| (n.to_string(), v.to_string()));
        let all: Option<Vec<_>> = out.strip_suffix('\n').unwrap_or(out).split('\n').map(line).collect();
        // tmux always has these, so one that is not there was cut
        let whole = |all: &Vec<(String, String)>| OTHER_OPTIONS.iter().all(|(_, o)| all.iter().any(|(n, _)| n == o));
        all.filter(whole).ok_or_else(|| Parsed::Cut(cut_words("option read")))
    };
    let mut argv = vec!["show-options", "-g", "-F", &format];
    for (flags, o) in OTHER_OPTIONS {
        argv.extend([";", "show-options", flags, "-F", &format, o]);
    }
    let read = reread(&argv, "option read", None, parse);
    read.map(|(all, _)| all).map_err(|e| match e {
        Reread::Tmux(e) => format!("tmux gave no settings: {e}"),
        Reread::Cut(why) | Reread::Bad(why) => why,
    })
}

/// What tmux passes on to a job for each of `names`, environment variables or tmux's own formats, empty for one
/// that is unset: a format reads the environment as a job gets it, the session's before the server's.
pub(crate) fn passed_on(names: &[&str]) -> Result<Vec<String>, String> {
    let each = names.iter().map(|n| format!("#{{s/\u{1f}/ /:{n}}}"));
    let format = format!("{}{READ_END}", each.collect::<Vec<_>>().join("\u{1f}"));
    let parse = |out: &str| {
        let all = unended(out.strip_suffix('\n').unwrap_or(out)).map(|o| o.split('\u{1f}').map(String::from).collect::<Vec<_>>());
        all.filter(|a| a.len() == names.len())
            .ok_or_else(|| Parsed::Cut(cut_words("environment read")))
    };
    let read = reread(&["display-message", "-p", &format], "environment read", None, parse);
    read.map(|(all, _)| all).map_err(|e| match e {
        Reread::Tmux(e) => format!("tmux gave no environment: {e}"),
        Reread::Cut(why) | Reread::Bad(why) => why,
    })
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
/// each but [`Kind::Failed`] ([`Kind::word`]), whose line has the words of the fault instead.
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
    /// The kind's word in the log's line after `failed`, none for [`Kind::Failed`].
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

/// Every pane but cockpit's own ([`NOT_OWN`]), one row of `fields` split by `sep` per pane, off
/// [`slot_listing`]. The first of `fields` is `#{pane_id}`. tmux lists a pane once per session its
/// window is in, by a session group or a link. The first of those rows is kept, so a caller may take
/// a pane's id as the name of one row (#3046).
pub(crate) fn pane_listing(label: &str, fields: &str, sep: char) -> Result<Vec<String>, Reread> {
    Ok(once(slot_listing(label, fields, sep)?, sep))
}

/// `rows` without those whose first field an earlier one has.
fn once(mut rows: Vec<String>, sep: char) -> Vec<String> {
    let mut seen = HashSet::new();
    rows.retain(|row| seen.insert(row.split(sep).next().unwrap_or_default().to_string()));
    rows
}

/// What a popup's size comes from ([`popup_read`]).
pub(crate) struct PopupRead {
    /// `@cockpit_popup_width` and `_height` as they are, empty when unset
    pub width: String,
    pub height: String,
    /// tmux's `status` in the target's session: `on`, `off`, or a count of rows
    pub status: String,
    /// one row for each pane, as [`pane_listing`] gives them
    pub panes: Vec<String>,
}

/// The options that size a popup on `target`, and with `fields` every pane's row of them split by a space
/// ([`pane_listing`]). One tmux call for all of it, as each holds the popup back.
pub(crate) fn popup_read(target: &str, fields: Option<&str>) -> Result<PopupRead, String> {
    let own = format!("#{{s/\n/ /:@cockpit_popup_width}}\u{1f}#{{s/\n/ /:@cockpit_popup_height}}\u{1f}#{{status}}{READ_END}");
    let row = format!("{NOT_OWN} {}{READ_END}", fields.unwrap_or_default());
    let mut args = vec!["display-message", "-p", "-t", target, &own];
    if fields.is_some() {
        args.extend([";", "list-panes", "-a", "-F", &row]);
    }
    let parse = |out: &str| {
        let cut = || Parsed::Cut(cut_words("popup's size"));
        let (own, rows) = out.split_once('\n').ok_or_else(cut)?;
        let own: Vec<&str> = unended(own).ok_or_else(cut)?.split('\u{1f}').collect();
        let [width, height, status] = own[..] else { return Err(cut()) };
        Ok(PopupRead {
            width: width.into(),
            height: height.into(),
            status: status.into(),
            panes: once(shown_rows(rows, ' ')?, ' '),
        })
    };
    reread(&args, "popup size", None, parse).map(|(read, _)| read).map_err(|e| match e {
        Reread::Tmux(e) => e.to_string(),
        Reread::Cut(why) | Reread::Bad(why) => why,
    })
}

/// Every pane but cockpit's own ([`NOT_OWN`]), one row of `fields` split by `sep` per pane and
/// session its window is in, as a layout save and the sessions list need it: the
/// one listing of all panes for a layout save, the poller, the check of which pane runs a session
/// (`resume::panes`), the sweep's list of config dirs, goto's and msg's list ([`pane_dirs`]) and
/// the accounts' ([`agents_on`]) (#2718), `label` naming the listing in the log's line for each
/// cut answer ([`reread`]). [`NOT_OWN`] is the row's first field and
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
/// that test, so a cut filter only leaves a pane to the next sweep. A row cut short is skipped,
/// or meets `gone`'s guard, which clears only on a test read whole in the server
/// (`panestate::guard_whole`). Its fields, the pane, its pid, `@cockpit_claude_pid` and
/// `@cockpit_agent_cmd`, hold no newline.
pub(crate) fn slot_listing(label: &str, fields: &str, sep: char) -> Result<Vec<String>, Reread> {
    pane_listing_by(tmux_said, label, &["-a"], fields, sep)
}

/// [`slot_listing`] of the panes `list-panes` with `scope` lists (`-a` every pane), each read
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
    let fmt = format!("{NOT_OWN}{sep}{fields}{READ_END}");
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

/// [`pane_listing`]'s parse of tmux's answer `out`: each row without its [`NOT_OWN`] and its end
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
    /// tmux's format time limit cut each try of a call of [`tmux_owned`]'s, in [`cut_words`]. What
    /// the call was to do is not done, and it says nothing of a pane or a buffer.
    Cut(String),
}

impl std::fmt::Display for TmuxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TmuxError::NoAnswer => f.write_str(&no_answer(None)),
            TmuxError::Unreachable => f.write_str(UNREACHABLE),
            TmuxError::Failed(said) | TmuxError::Cut(said) => f.write_str(said),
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
                TmuxError::Failed(said) | TmuxError::Cut(said) => write!(f, "tmux {word} failed: {said}"),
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
    tmux_ran_in(c, args, Stdio::null())
}

/// `a` as tmux takes it whole: tmux reads a `;` at the end of an argument as the end of its command, so a name
/// or a folder that ends in one would be cut there (#3238). [`tmux_ran_in`] passes each
/// argument through here. A `;` alone does end a command, so a value that can be just `;` goes through
/// [`crate::branch::semi_esc`], whose `\;` stays.
fn whole(a: &str) -> String {
    match a.strip_suffix(';') {
        Some(s) if !s.is_empty() && !s.ends_with('\\') => format!("{s}\\;"),
        _ => a.into(),
    }
}

/// [`tmux_ran`] with a stdin of its own.
fn tmux_ran_in<S: AsRef<str>>(c: &[String], args: &[S], input: Stdio) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), TmuxError> {
    use crate::panel::capture::{ErrOut, Unended, bounded_in, ended, unwaited};
    let no_tmux = || TmuxError::Unreachable;
    let Some(prog) = c.first() else { return Err(no_tmux()) };
    let mut cmd = Command::new(prog);
    cmd.args(&c[1..]).args(args.iter().map(|a| whole(a.as_ref())));
    let g = bounded_in(cmd, input, ErrOut::Piped).map_err(|_| no_tmux())?;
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
fn tmux_on(c: &[String], args: &[&str], input: Stdio) -> Result<String, TmuxError> {
    let (st, out, err) = tmux_ran_in(c, args, input)?;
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
    write_by(args, || tmux_owned(args))
}

/// [`tmux_write_said`] with a stdin of its own. No hook makes one, so it has no [`tmux_owned`] test.
fn tmux_write_in(args: &[&str], input: Stdio) -> Result<String, WriteError> {
    let argv = tmux_argv();
    write_by(args, || said_unless(refuses(&argv), &argv, args, input))
}

/// The write `args` made by `call`, unless `COCKPIT_READONLY` is set.
fn write_by(args: &[&str], call: impl FnOnce() -> Result<String, TmuxError>) -> Result<String, WriteError> {
    if readonly() {
        return Err(WriteError::Refused("COCKPIT_READONLY is set".into()));
    }
    call().map_err(|e| match e {
        TmuxError::NoAnswer => WriteError::Late(call_word(args).to_string()),
        e => WriteError::Refused(e.to_string()),
    })
}

/// #3070: the option that holds the process a restart or an account switch started in the pane
/// ([`crate::resume::respawn_args`]).
pub(crate) const STARTED: &str = "@cockpit_started";

/// #3070: the pane this process's writes speak for, with [`replaced_test`], once [`speaks_for`] set it.
static SPEAKS: OnceLock<(String, String)> = OnceLock::new();

/// #3070: set once tmux refused a write of this process by that test.
static REPLACED: AtomicBool = AtomicBool::new(false);

/// #3070: from here on each tmux write of this process speaks for the claude above it in `pane`,
/// and lands only while cockpit has put no other in its place ([`tmux_owned`]). A walk of the
/// parents that cannot read a process sets no test, so the writes go as they are.
pub(crate) fn speaks_for(pane: &str) {
    if let Some(up) = parents_by("self", |pid, name| proc_bytes(pid, name, CMDLINE_MAX)) {
        let _ = SPEAKS.set((pane.to_string(), replaced_test(pane, &up)));
    }
}

/// The test of this process's writes, for a script that makes its own ([`speaks_for`]).
pub(crate) fn spoken_test() -> Option<&'static str> {
    SPEAKS.get().map(|(_, test)| test.as_str())
}

/// Whether tmux refused a write of this process, as its claude is no longer the pane's (#3070).
pub(crate) fn replaced() -> bool {
    REPLACED.load(Ordering::Relaxed)
}

/// #3070: an option's name as a tmux format. It reads `refused`, which names no option, when
/// [`STARTED`] on `pane` is the pane's process now and that process is none of `up`, the writer's
/// parents: a restart put it there after the writer's claude. Else it reads `@none`, which nobody
/// sets. With no mark, an older process's mark, or no such pane, it reads `@none` too.
fn replaced_test(pane: &str, up: &[String]) -> String {
    format!(
        "#{{?#{{&&:#{{&&:#{{==:#{{pane_id}},{pane}}},#{{==:#{{{STARTED}}},#{{pane_pid}}}}}},#{{?#{{m/r:^({})$,#{{pane_pid}}}},0,1}}}},refused,@none}}",
        up.join("|")
    )
}

/// `args` in one tmux call, behind this process's test when it has one ([`speaks_for`]). The test
/// is an unset of the option it names, first in the call and without `-q`: tmux fails on `refused`
/// and drops the rest of the call (cmd-queue.c, `cmdq_remove_group`). A name that tmux's format time
/// limit cut is empty, which is no refusal: the call goes again, [`READ_TRIES`] times in all and
/// each behind the test, then fails ([`TmuxError::Cut`]). A name cut later in the call reads the same, and
/// is sent again too. Only the name after `option:` tells the two apart, as tmux calls an empty one
/// ambiguous or invalid by its version (#3446). `am_tmux` in scripts/agent-state is this rule for a
/// script.
pub(crate) fn tmux_owned(args: &[&str]) -> Result<String, TmuxError> {
    let Some((pane, test)) = SPEAKS.get() else { return tmux_said(args) };
    let call = [&["set-option", "-gu", "-t", pane, test, ";"], args].concat();
    for n in 1..=READ_TRIES {
        match tmux_said(&call) {
            Err(TmuxError::Failed(said)) if said.ends_with("option:") => cut_line("claude test", Some(pane), n),
            Err(TmuxError::Failed(said)) if said == "invalid option: refused" => {
                REPLACED.store(true, Ordering::Relaxed);
                return Err(TmuxError::Failed(said));
            }
            r => return r,
        }
    }
    Err(TmuxError::Cut(cut_words(&format!("claude test {pane}"))))
}

/// `text` in a file in memory, for a tmux call to read: as an argument it shows in `ps`.
fn in_memory(text: &str) -> Result<std::fs::File, WriteError> {
    use std::io::{Seek, Write};
    let file = || -> std::io::Result<std::fs::File> {
        // SAFETY: a plain call with a C string; the fd is checked, and owned by the File alone.
        let mut f = unsafe {
            let fd = libc::memfd_create(c"copy".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd)
        };
        f.write_all(text.as_bytes())?;
        f.rewind()?;
        Ok(f)
    };
    file().map_err(|e| WriteError::Refused(e.to_string()))
}

/// #3012: `text` into a tmux buffer, and to the clipboard of `client`'s terminal, whatever
/// `set-clipboard` is. With no client named, tmux picks the one this process runs in. `Ok(false)`:
/// `client` is gone, so only the buffer has the text. tmux says nothing of it (load-buffer is
/// CMD_CLIENT_CANFAIL), so the same call lists the clients.
pub(crate) fn tmux_copy(text: &str, client: Option<&str>) -> Result<bool, WriteError> {
    let mut args = vec!["load-buffer", "-w"];
    args.extend(client.into_iter().flat_map(|c| ["-t", c]));
    args.extend(["-", ";", "list-clients", "-F", "#{client_name}"]);
    let there = tmux_write_in(&args, in_memory(text)?.into())?;
    Ok(client.is_none_or(|c| there.lines().any(|l| l == c)))
}

/// #3010: `text` of the panel on `pane` into a tmux buffer of its own name, which is given back. The name has
/// milliseconds and the pid. `unsent_load` in scripts/cockpit-panel has seconds, the pid and a number, so
/// neither takes the other's name. The clipboard is left alone.
pub(crate) fn tmux_keep(text: &str, pane: &str) -> Result<String, WriteError> {
    let at = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_millis());
    let name = format!("cockpit-unsent-{}-{at}-{}", pane.trim_start_matches('%'), std::process::id());
    tmux_write_in(&["load-buffer", "-b", &name, "-"], in_memory(text)?.into())?;
    Ok(name)
}

/// The newest text that [`tmux_keep`] put into a buffer for `pane`.
pub(crate) fn last_kept(pane: &str) -> Option<String> {
    let its = format!("cockpit-unsent-{}-", pane.trim_start_matches('%'));
    let all = tmux(&["list-buffers", "-F", "#{buffer_name}"])?;
    let name = all.lines().filter(|n| n.starts_with(&its)).max()?;
    tmux(&["show-buffer", "-b", name])
}

/// Starts the sh command `cmd` in the background of a tmux job, outside this process's tree, so it
/// outlives this process and a claude above it. tmux expands a run-shell's text as a format, and
/// past its 100 ms limit it runs nothing with no error (#2955). So the job's shell answers:
/// run-shell with no `-b` hands its output back, and `started` says that the shell has the text. It
/// holds this process alone, not the server. The text goes through [`fesc`](crate::branch::fesc),
/// which leaves tmux nothing to expand, so `cmd` holds an option's value, never its name. tmux
/// checks the limit before such a text and never inside it (3.8 format.c:6717), so an empty answer
/// says that none of it ran, and it asks again. One case breaks that: tmux ends a client that
/// stalls over 10 s with status 0 and its output unsent (3.8 server-client.c:2373), so the job ran
/// and a second one starts. Each `cmd` must bear that. A tmux that fails tells nothing, so it is not
/// asked again. `start_deliver` in scripts/lib/review-fleet.sh is the scripts' copy of this.
pub(crate) fn start_job(cmd: &str) -> Result<(), WriteError> {
    let job = crate::branch::fesc(&format!("{{ {cmd}; }} >/dev/null 2>&1 & echo started"));
    for _ in 0..READ_TRIES {
        let said = tmux_write_said(&["run-shell", &job])?;
        if said.trim_end() == "started" {
            return Ok(());
        }
    }
    Err(WriteError::Refused(format!("tmux ran none of it, {READ_TRIES} times")))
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
    if let Ok(p) = std::env::var("COCKPIT_LOG") {
        log_to(std::path::Path::new(&p), s);
    }
}

/// [`log`]'s line, in the log `p`.
fn log_to(p: &std::path::Path, s: &str) {
    let open = || OpenOptions::new().append(true).create(true).open(p);
    let f = match open() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let _ = p.parent().map(std::fs::create_dir_all);
            open()
        }
        f => f,
    };
    let Ok(f) = f else { return };
    let mut f = roll(f, p, LOG_CAP, open);
    let us = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    // one write(2) on an O_APPEND fd: lines from several processes never interleave. The text is
    // escaped as restore::escaped escapes it, so a path or a reason that breaks a line stays on its
    // event's line (#2024).
    let _ = f.write_all(format!("{us} {}\n", crate::layout::restore::escaped(s)).as_bytes());
}

/// An error on the client's message line, as `cockpit: <said>`, until a key when `held`, else for tmux's
/// `display-time`.
pub(crate) fn say(said: &str, held: bool) {
    let shown = crate::pick::shown_error(&format!("cockpit: {said}"));
    let hold: &[&str] = if held { &["-d", "0"] } else { &[] };
    tmux_set(&[&["display-message"], hold, &["-l", &shown]].concat());
}

/// [`say`] of a hook, with `why` in the log the hook names, or beside it when it names none (hook_log in
/// scripts/lib/hook.sh).
pub(crate) fn say_why(said: &str, why: &str) {
    match std::env::var("COCKPIT_LOG").ok().filter(|p| !p.is_empty()) {
        Some(p) => say_logged(said, why, std::path::Path::new(&p), true),
        None => say(&format!("{said}: {why}"), true),
    }
}

fn say_logged(said: &str, why: &str, log: &std::path::Path, held: bool) {
    log_to(log, why);
    say(
        &format!("{said}. Why: {}", crate::store::home_path(&log.display().to_string())),
        held,
    );
}

/// Tells the client that the agents' states may be old, with `why` in the log: COCKPIT_LOG, or the one that
/// `tui_log` in scripts/lib/xdg.sh names, as a tmux hook sets none. state_old in lib/fmt.sh is the hooks' own.
pub(crate) fn say_state_old(why: &str, held: bool) {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let log = var("COCKPIT_LOG")
        .map(std::path::PathBuf::from)
        .or_else(|| crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref()).map(|d| d.join("tui.log")));
    match log {
        Some(p) => say_logged(STATE_OLD, why, &p, held),
        None => say(&format!("{STATE_OLD}: {why}"), held),
    }
}

/// What the client and the board say when the agents' states may be old.
pub(crate) const STATE_OLD: &str = "agents may show an old state. Press prefix R";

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

/// A part of the board (#3281), in the order they stand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    /// who waits for you, who failed, whose empty circle blinks, and whose answer you have not seen
    Needs,
    #[default]
    Running,
    /// the turn ended and something of it still runs
    Behind,
    /// done, idle or ended, and the board was opened from its pane
    Here,
    /// done, idle or ended
    Done,
}

/// Declared in rank order: the derived `Ord` is the fleet sort.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    NeedsInput,
    Error,
    Running,
    /// The turn ended and something it started still runs.
    Behind,
    Done,
    #[default]
    Unknown,
}

/// What each screen, tile and notice says of an agent whose state is [`State::NeedsInput`], after a count or a name.
pub const WAITS_FOR_YOU: &str = "waiting for you";

impl State {
    /// The `--json` spelling; `Unknown` is `""`, never a word.
    pub fn as_str(self) -> &'static str {
        match self {
            State::NeedsInput => "needs-input",
            State::Error => "error",
            State::Running => "running",
            State::Behind => "behind",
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
            "behind" => State::Behind,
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
    /// The conversation that the pane's claude runs, also behind another program ([`conversation`]), or with no
    /// claude named, that of a row that has not ended: its job's, or the one found for an agent with none of
    /// cockpit's hooks. Empty with none.
    pub holds: String,
    /// The session of its agent is still asked for ([`agents::asking`]), so `holds` may yet get one.
    pub looks: bool,
    /// `@cockpit_claude_pid`, the claude its hooks named ([`agents::named_now`])
    pub claude: String,
    /// `@cockpit_agent_cmd`, the command tmux named the pane by when the hooks named that claude
    pub claude_cmd: String,
    pub path: String,
    /// the dir the git facts came from, as `workdir::choose` picks it (#452, #1343)
    pub dir: String,
    pub root: String,
    pub queued: String,
    pub pid: String,
    pub review: String,
    /// What its open panel does, empty with none (Field::Panel)
    pub panel: String,
    /// The newest tool call: its kind, a short word such as `Run`, and what it works on (`data::words`)
    pub kind: &'static str,
    pub doing: String,
    /// What a second line may add to `doing`, such as the command behind its description
    pub doing_more: String,
    /// Whether that call still runs, and the seconds since it was made
    pub doing_runs: bool,
    pub doing_since: Option<u64>,
    /// The commands that the turn waits for, the one that runs longest first
    pub commands: Vec<words::Command>,
    /// The commands of `behind` that are known, each with its entry's id
    pub tasks: Vec<words::Command>,
    /// The first line of the newest thing it said, and all of it
    pub said: String,
    pub said_all: String,
    /// What it said last in its newest turn ([`said_now`]): empty when nothing, `None` when that isn't known
    pub said_now: Option<String>,
    pub asked: String,
    pub loc: String,
    pub pm: String,
    /// what the board shows of the work in its folder, none until git has read it
    pub work: Option<Arc<fleet::Work>>,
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
    /// #3281: the part of the board it stands in, and the digit that picks it there, 0 for none. The
    /// board's own: no read sets them.
    pub part: Part,
    pub num: u8,
    /// #460: `@cockpit_job_name`, the background job the poller bound this viewer
    /// pane to by its job marker; cleaned, since a job's name is untrusted. `""` when unbound.
    pub job: String,
    /// #2116: an agent's name, Field::AgentName, the plugin's `@cockpit_agent_name`: its
    /// description (#3064), else its session's title, else its folder's name, the one [`workdir::choose`] picked at the agent's last move or
    /// session start, or before any, the last part of its current path. `""` for a pane that is no
    /// agent's, whose window names it, and where the plugin's formats are not loaded.
    pub agent_name: String,
    /// #3281: the process of the claude that `doing`'s message goes to, until [`name_messages`] has named it
    pub doing_to: String,
    /// #1330 A2: the model of the newest main-thread model call: `opus` for a
    /// `claude-opus-…` id, else the raw id cleaned; never a guessed name
    pub model: String,
    /// #1330 A2: that call's context, input + cache_read + cache_creation tokens;
    /// `None` when no row in the window has usage
    pub ctx: Option<u64>,
    /// #1409: the pane's own name, `@cockpit_role` (Field::Role), cleaned; `""` when it has
    /// none. Shown before the title, never in its place: [`role_title`]
    pub role: String,
    /// `@cockpit_desc`: what the agent does, as it said itself or as cockpit took it from the session
    pub desc: String,
    /// #1600: the 5-hour and weekly allowance the status line shim read, `@panestate_rl`
    /// (Field::Allowance), as the fetch saw it; `None` when the pane has none, it is not the shim's
    /// shape, or no window of it is still open
    pub allow: Option<Allowance>,
    /// #1601: the name of the account that pays for the pane's claude ([`named_account`]), `?` where nobody can tell
    /// (#3408). `None` with one account or none, as there is no other to tell it from, and for an ended claude whose
    /// account is not known. Set by the fetch only
    pub account: Option<String>,
    /// the number of its session, `@cockpit_num` (Field::SessionNum), none for a tenth session
    pub session_num: Option<u8>,
    /// what its status line said last of its branch's pull request (Field::Pr)
    pub pr: Option<pull::Said>,
    /// the PR and issue numbers its claude named (Field::Numbers)
    pub numbers: Option<numbers::Numbers>,
    /// What GitHub knows of both, and its branch's pull request. Set by the board's fetch only ([`github::fill`])
    pub github: github::Told,
    /// That account's email, or why nobody can tell it
    pub account_more: String,
    /// its claude pays with a key or token of its own (#3408)
    pub own_key: bool,
    /// The turn's start, and its end once it is over ([`crate::behind::TURN`])
    pub turn: (Option<u64>, Option<u64>),
    /// What still runs behind a turn that ended, the newest first ([`crate::behind::sort`]). While a turn runs or waits for you, what it
    /// runs in the background, without its agents. Empty in any other state
    pub behind: Vec<crate::behind::Behind>,
    /// When a running turn that is quiet did something last ([`crate::behind::QUIET`])
    pub quiet_at: Option<u64>,
    /// When a client last opened the pane while something still ran behind its turn ([`crate::behind::OPENED`])
    pub opened: Option<u64>,
    /// When the person's turn ended whose answer they have not looked at since ([`crate::hook::plugins::unseen::UNSEEN`])
    pub unseen: Option<u64>,
    /// How many messages of other agents it has not read, and whether its mod is the one that wakes it for them
    pub unread: usize,
    pub wakes: bool,
    /// The board was opened from this pane. Set by the board
    pub here: bool,
    /// #2673: auto mode left the pane's claude on its closed account, as its draft gate left the
    /// restart, and the window has not ended at the fetch ([`spent_live`], Field::Spent)
    pub spent: bool,
    /// #1506: the open main-thread AskUserQuestion or plan, read whole by the transcript fold (the rule
    /// [`transcript::open_ask`] names); `None` when none is open or the transcript is not read.
    /// The question window opens from it and closes when it goes or another takes its place
    pub ask: Option<crate::ask::model::Ask>,
    /// #1507: the transcript [`Pane::ask`] was read from, which names the session its answer goes to
    pub ask_in: Option<std::path::PathBuf>,
    /// The first question of `ask`, as it may be shown
    pub question: Option<words::Asked>,
    /// While it waits for you: the hooks named a call that waits for your yes ([`words::permit`])
    pub permit: bool,
    /// While it waits for you: all that wait, the oldest first
    pub waits: Vec<words::Wait>,
    /// The board can answer `ask`: a hook waits for it
    pub answers: bool,
    /// #2976: a program other than a shell and the claude is in front ([`other_in_front`]), so what
    /// that claude's hooks left on the pane is not shown as this one's
    pub other: bool,
}

/// #2673: whether Field::Spent's value `raw`, the spent mark of the pane's own claude ([`SPENT`]),
/// is one auto mode writes, `<end> <claude>`, and its window has not ended at `now`. Its
/// end is digits alone ([`agents::all_digits`]), and its claude a name the hooks write
/// ([`agents::names_claude`]): any other value shows nothing.
pub(crate) fn spent_live(raw: &str, now: u64) -> bool {
    let Some((end, claude)) = raw.split_once(' ') else {
        return false;
    };
    agents::all_digits(end) && end.parse::<u64>().is_ok_and(|e| now < e) && agents::names_claude(claude)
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
/// `accounts switch`'s `--yes` (all) or `--yes=<word>` gives it: `text`, the
/// loss of unsent or queued text, and `background`, a background command claude would
/// lose track of (#2671). `dropped` is what a resume
/// starts the claude without that changes its session: a flag, bypassPermissions, or a login or
/// provider variable (#2671). `conversation`, `accounts switch`'s `--yes=conversation`, is a restart
/// that cannot resume the pane's conversation (#2902). A yes covers only what it names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Yes {
    pub text: bool,
    pub background: bool,
    pub dropped: bool,
    pub conversation: bool,
}

impl Yes {
    /// The words it holds, a space between two, as `$COCKPIT_ACTION.yes` carries them and each
    /// `--yes=<word>` names one. `None` for none.
    pub fn words(self) -> Option<String> {
        let words = [
            (self.conversation, "conversation"),
            (self.dropped, "dropped"),
            (self.text, "text"),
            (self.background, "background"),
        ];
        let said: Vec<&str> = words.iter().filter(|(on, _)| *on).map(|(_, w)| *w).collect();
        (!said.is_empty()).then(|| said.join(" "))
    }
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
    /// something still runs behind the turn, and an automatic path asks
    Behind,
}

/// #2671: what [`Pane::busy`] finds of a pane's claude: between turns, between turns for all it can
/// tell but with background work that may still run, which a person is asked about before a
/// restart and auto mode restarts none for (#2838), or busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Free,
    Ask(Doubt),
    Busy(Busy),
}

/// #2671: why [`Pane::busy`] cannot tell that no background work of a claude runs.
/// Two of the states say nothing of it: Esc fires no Stop, nor does a claude
/// that has had no prompt yet, and the turn that ends in an error fires StopFailure, not Stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// the hooks set no state, or only the transcript gave one: before its first prompt, or after
    /// Esc cut a turn
    NoState,
    /// the hooks' `error`, the end of a turn that failed
    Error,
    /// the hooks' `behind`: something the turn started still runs
    Behind,
}

impl Doubt {
    /// #2671: what the switch's second read ([`unchanged`]) names for `self` in its refusal of a
    /// claude it first read as [`Verdict::Free`].
    pub(crate) fn now(self) -> &'static str {
        match self {
            Doubt::NoState => "no state from its hooks",
            Doubt::Error => "error",
            Doubt::Behind => "something it started still running",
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
            Busy::Behind => "something it started still running".to_string(),
        }
    }
}

/// #1600: one window of a status line reading, at the fetch: the share used, in whole
/// percent rounded up, the seconds left until it resets, whether the share left is at or
/// under the window's warning line (#1602), and the seconds until it is used up, for one that runs
/// ahead of its pace ([`runs_out`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub used: u8,
    /// None for a window that has not begun: nothing of it is used, and no reset is set.
    pub left: Option<u64>,
    pub warn: bool,
    pub out: Option<u64>,
}

impl Window {
    /// Whether it says so with a mark and a colour: it runs low, or ahead of its pace, or is used up.
    pub fn low(&self) -> bool {
        self.warn || self.out.is_some() || self.used == 100
    }

    /// The seconds until it is used up at its pace, None once that time is over: then the account was at rest
    /// since the reading, and only its reset is sure.
    pub fn runs_out(&self) -> Option<u64> {
        self.out.filter(|&s| s > 0)
    }
}

/// The furthest a window's reset can be: a week and an hour. A reset further away, or one
/// already past, is not the window's now, so it shows nothing (#1600).
pub const RESET_MAX: u64 = 7 * 86400 + 3600;

/// The weekly window's length, and its first part, in which it never runs ahead (#1602).
pub(crate) const WEEK: (u64, u64) = (7 * 86400, 86400);
/// The same of the 5-hour window (#3238).
pub(crate) const FIVE: (u64, u64) = (5 * 3600, 1800);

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
/// the shim read it, counted from the minute it stamped, and each window still open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowance {
    pub age: u64,
    pub five: Option<Window>,
    pub week: Option<Window>,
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
        let age = now.saturating_sub(at);
        let window = |w: Option<(u8, Option<u64>)>, line: Option<u8>, kind: (u64, u64)| {
            let (used, reset) = w?;
            let left = reset.map(|r| r.saturating_sub(now));
            let warn = line.is_some_and(|l| 100 - used <= l);
            let out = left.and_then(|left| runs_out(used, left, age, kind)).map(|s| s.saturating_sub(age));
            left.is_none_or(|l| (1..=RESET_MAX).contains(&l))
                .then_some(Window { used, left, warn, out })
        };
        let (five, week) = (window(w5, lines.five, FIVE), window(w7, lines.week, WEEK));
        let a = Allowance { age, five, week };
        (a.five.is_some() || a.week.is_some()).then_some(a)
    }
}

/// #1603: a reading's fields: the minute it was read, then the 5-hour and the weekly window, each
/// its used share and its reset, or `None` ([`reading_fields`]).
pub(crate) type Fields = (u64, [Option<(u8, Option<u64>)>; 2]);

/// #1603: the fields of `@panestate_rl` as scripts/agent-context writes them, for
/// [`Allowance::parse`] and for an account's kept reading: the minute it was read, then each
/// window's used share and reset in epoch seconds, `None` for `-_-`, the one spelling of a window
/// the payload lacked. A reset alone is `-` for a window that has not begun. `None` for a value of another shape: another count of fields, a share over
/// 100, a number not plain digits.
pub(crate) fn reading_fields(s: &str) -> Option<Fields> {
    let num = |x: &str| if agents::all_digits(x) { x.parse::<u64>().ok() } else { None };
    let window = |u: &str, r: &str| -> Option<Option<(u8, Option<u64>)>> {
        if (u, r) == ("-", "-") {
            return Some(None);
        }
        Some(Some((
            u8::try_from(num(u)?).ok().filter(|&n| n <= 100)?,
            if r == "-" { None } else { Some(num(r)?) },
        )))
    };
    let f: Vec<&str> = s.split('_').collect();
    let [at, u5, r5, u7, r7] = f[..] else { return None };
    Some((num(at)?, [window(u5, r5)?, window(u7, r7)?]))
}

/// #1602, claude-swap's pace rule (`src/claude_swap/pace.py`): a window runs ahead when its used
/// share is 15 points or more over the share of its time gone, and never in its first part, the
/// `quiet` seconds of `span`. The time gone is the reading's, `age` seconds before the fetch, as
/// pace.py measures at its snapshot. Gives the seconds from the reading until it is used up at that pace,
/// and None for one that is used up.
fn runs_out(used: u8, left: u64, age: u64, (span, quiet): (u64, u64)) -> Option<u64> {
    let gone = span.saturating_sub(left.saturating_add(age));
    let used = u64::from(used);
    let ahead = used < 100 && gone >= quiet && used * span >= 15 * span + 100 * gone;
    ahead.then(|| gone * (100 - used) / used)
}

/// #1602: a warning line's option as the board reads it: unset is `default`, anything else a
/// whole number from 0 to 100.
pub(crate) fn warn_line(v: &str, default: u8) -> Result<u8, String> {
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

/// #1602: the two lines' defaults, the 5-hour window's and the weekly one's.
pub(crate) const WARN_AT: (u8, u8) = (10, 3);

thread_local! {
    /// #1602: the 5-hour window's line, 10 unset.
    static WARN_5H: KeptOption<Option<u8>> = const { KeptOption::new("@cockpit_warn_5h", |name, read| warn_line_of(name, read, WARN_AT.0)) };
    /// #1602: the weekly window's line, 3 unset.
    static WARN_7D: KeptOption<Option<u8>> = const { KeptOption::new("@cockpit_warn_7d", |name, read| warn_line_of(name, read, WARN_AT.1)) };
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
            // nothing on a row shows it: the message box reads it at its own pace
            holds: _,
            looks: _,
            claude,
            claude_cmd: _,
            path,
            dir,
            root,
            queued,
            pid,
            review,
            panel,
            kind,
            doing,
            doing_more,
            doing_runs,
            doing_since: _,
            commands,
            tasks,
            said,
            said_all,
            said_now,
            asked,
            loc,
            pm,
            work,
            since: _,
            asked_since: _,
            idle_since: _,
            win,
            subs_n,
            subs,
            subs_unread,
            ended,
            part,
            num,
            job,
            agent_name,
            doing_to: _,
            model,
            ctx,
            role,
            desc,
            allow: _,
            account,
            account_more,
            own_key,
            session_num,
            pr,
            numbers,
            github,
            state_from_transcript,
            turn,
            behind,
            quiet_at,
            opened,
            unseen,
            unread,
            wakes,
            here,
            spent,
            ask,
            // where the ask is read from is never drawn
            ask_in: _,
            // it goes with the id of `ask`
            question: _,
            permit,
            waits,
            answers,
            other,
        } = self;
        [
            id,
            wher,
            name,
            cmd,
            title,
            msg,
            sess,
            claude,
            path,
            dir,
            root,
            queued,
            pid,
            review,
            panel,
            doing,
            doing_more,
            said,
            said_all,
            asked,
            loc,
            pm,
            win,
            job,
            agent_name,
            model,
            role,
            desc,
            account_more,
        ]
        .hash(h);
        (state, subs_n, ended, part, num, ctx, account, kind, session_num).hash(h);
        (pr, numbers, github, own_key, permit, waits, answers).hash(h);
        (state_from_transcript, spent, other, work, doing_runs, said_now).hash(h);
        (commands, tasks).hash(h);
        (turn, behind, quiet_at, opened, unseen, here, unread, wakes).hash(h);
        // an ask is drawn by its text, in `msg`; its id says when another took its place
        ask.as_ref().map(|a| a.use_id.as_str()).hash(h);
        // Sub hashes only what changes its drawing: never `started`.
        subs.hash(h);
        // #2876: drawn as whether it is read, never by where
        subs_unread.is_some().hash(h);
    }
}

impl Pane {
    /// #1725, #2671: whether this pane's claude is between turns for `by`, the one rule of it. A
    /// running turn or one waiting for an answer holds it, and so does a background subagent
    /// ([`Pane::subs_running`], #1984): a Stop with subagents in flight is a pause, and a restart
    /// would end them. The hooks' `done` frees it. After their `error`, which a turn that hit a
    /// limit leaves, its background work may still run ([`Verdict::Ask`]): a `Person` is asked
    /// before a restart, and `Auto` restarts none (#2838). With no state from the hooks, or one only
    /// the transcript filled in ([`Pane::state_from_transcript`], which `accounts switch` does not
    /// read), `Auto` holds it ([`Busy::NoState`]), and a `Person` is asked too: such a claude may be
    /// one that has had no prompt yet, or one whose turn Esc cut. In `behind` something still runs, so
    /// `Auto` holds it and a `Person` is asked: a dev server never ends. A person's claude is also held,
    /// unless the hooks say done, by a background job the pane shows.
    pub fn busy(&self, by: Asker) -> Verdict {
        match self.state {
            State::Running => return Verdict::Busy(Busy::Running),
            State::NeedsInput => return Verdict::Busy(Busy::Asking),
            _ => {}
        }
        let doubt = match by {
            Asker::Auto if self.doubt() == Some(Doubt::NoState) => return Verdict::Busy(Busy::NoState),
            Asker::Auto if self.doubt() == Some(Doubt::Behind) => return Verdict::Busy(Busy::Behind),
            _ => self.doubt(),
        };
        if matches!(by, Asker::Person { .. }) && doubt.is_some() && !self.job.is_empty() {
            return Verdict::Busy(Busy::Job);
        }
        if self.subs_running() > 0 {
            return Verdict::Busy(Busy::Subagents);
        }
        doubt.map_or(Verdict::Free, Verdict::Ask)
    }

    /// #2671: why a claude that runs no turn and waits for no answer may still run background
    /// work, from its state alone: none for the hooks' `done`, [`Doubt::Error`] for their
    /// `error`, and [`Doubt::NoState`] for no state from the hooks or one only the transcript
    /// gave. The one place the doubt is decided; [`Pane::busy`] asks it.
    pub(crate) fn doubt(&self) -> Option<Doubt> {
        match self.state {
            State::Done if !self.state_from_transcript => None,
            State::Error if !self.state_from_transcript => Some(Doubt::Error),
            State::Behind => Some(Doubt::Behind),
            _ => Some(Doubt::NoState),
        }
    }

    /// #1984: how many of this pane's background subagents run: none once the pane has ended
    /// (#301), as a crash leaves its subagents `Running`; else those its subagent files say run,
    /// or, with no files to read (no transcript, no `subagents/` dir), the hook's count,
    /// [`Pane::subs_n`]. The one rule for the count in the board's frame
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

    /// Whether a turn of its own runs now.
    pub fn works(&self) -> bool {
        self.state == State::Running && !self.ended
    }

    /// The sign of its state and its color at `now` ([`crate::theme::Theme::sign`]).
    pub fn sign(&self, th: &crate::theme::Theme, now: u64) -> (&'static str, ratatui::style::Color) {
        if self.calls_back(now) {
            return (th.g.done, th.running);
        }
        th.sign(self.state, self.began().map(|(t, _)| now.saturating_sub(t)))
    }

    /// Whether it finished with an answer that the person has not looked at.
    pub fn not_seen(&self) -> bool {
        // idle is what a claude that cockpit restarted reads, and it still has the answer
        self.unseen.is_some() && !self.ended && matches!(self.state, State::Done | State::Unknown)
    }

    /// Whether the board brings it up for that (#3482): it took no turn since for as long as a yellow sign takes to blink
    /// like the `!`.
    pub fn calls_back(&self, now: u64) -> bool {
        let over = self.unseen.max(self.turn.1);
        self.not_seen() && over.is_some_and(|t| now.saturating_sub(t) >= crate::theme::SINCE[1])
    }

    /// The second from which an agent in [`State::Behind`] counts: the end of its turn, as it may work again and again beside a
    /// task that is meant never to end. It is the start of the newest task where that is later, as for a teammate that you wake
    /// yourself, or where the end isn't known, and whether cockpit only saw it then. None in any other state. `@cockpit_since_pane` in statusbar.conf has the same for the tabs and the borders.
    pub fn began(&self) -> Option<(u64, bool)> {
        if self.state != State::Behind {
            return None;
        }
        let newest = self.behind.iter().find_map(|b| b.start.map(|t| (t, b.seen)));
        newest
            .filter(|(t, _)| Some(*t) > self.turn.1)
            .or(self.turn.1.map(|end| (end, false)))
    }

    /// The command of its task `b`, when it is known.
    pub(crate) fn command_of(&self, b: &crate::behind::Behind) -> Option<&words::Command> {
        self.tasks.iter().find(|c| c.id == b.id)
    }

    pub fn label(&self) -> &str {
        // #2116: an agent's name, in the order the plugin's format gives it; a pane that is no
        // agent's has none, and its window names it
        [&self.agent_name, &self.name]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or(NO_TITLE, |s| s.as_str())
    }

    /// The shortest name for it in a sentence: the one its agent was given, else the job it is bound to
    /// (#460), else [`Pane::label`], cleaned.
    pub fn called(&self) -> String {
        let named = [self.role.as_str(), &self.job].into_iter().find(|s| !s.is_empty());
        crate::pick::clean(named.unwrap_or_else(|| self.label()))
    }

    /// How many more asks wait behind the one that shows.
    pub fn more_asks(&self) -> usize {
        self.waits.len().saturating_sub(1)
    }

    /// [`Pane::more_asks`] as the words after it. Empty for none.
    pub fn and_more(&self) -> String {
        match self.more_asks() {
            0 => String::new(),
            n => format!(" and {n} more"),
        }
    }

    /// What it asks for, with [`Pane::and_more`].
    pub fn asks(&self) -> String {
        self.msg.clone() + &self.and_more()
    }

    /// What it does on one line, the kind and the text.
    pub fn does(&self) -> String {
        words::line(self.kind, &self.doing)
    }

    /// How a message or a title names the pane (#1407): its `session:window`, its name
    /// (#1409) and its [`Pane::label`], cleaned for the terminal. The %id stays for the log.
    pub fn full_label(&self) -> Label {
        Label {
            wher: crate::pick::clean(&self.wher),
            role: self.role.clone(),
            job: self.job.clone(),
            title: crate::pick::clean(self.label()),
        }
    }
}

/// What [`Pane::label`] says for a pane with no title.
pub const NO_TITLE: &str = "(no title)";

/// The most characters of a spelled [`Label`] a start note prints (#2683).
pub const LABEL_MAX: usize = 60;

/// A pane as a person reads it (#1407): its `session:window`, its name, `""` when it has
/// none (#1409), and its title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    pub wher: String,
    pub role: String,
    /// the background job it is bound to, `""` with none ([`Pane::job`])
    pub job: String,
    pub title: String,
}

impl Label {
    /// `session:window · role · title`, `dot` the theme's: the one place the `session:window`
    /// and the rest are joined. A pane with no name reads `session:window · title`.
    pub fn spelled(&self, dot: &str) -> String {
        format!("{} {dot} {}", self.wher, role_title(&self.role, &self.title, dot))
    }

    /// `name · session:window`, for a window that shows the rest itself.
    pub fn short(&self, g: &crate::theme::Glyphs) -> String {
        format!("{} {} {}", self.name(g), g.dot, self.wher)
    }

    /// The pane's name, its title when it has none, and the background job it is bound to.
    pub fn name(&self, g: &crate::theme::Glyphs) -> String {
        match (self.role.is_empty(), self.job.is_empty()) {
            (true, true) => self.title.clone(),
            (false, true) => self.role.clone(),
            (true, false) => format!("{} {}", g.arrow, self.job),
            (false, false) => format!("{} {} {} {}", self.role, g.dot, g.arrow, self.job),
        }
    }
}

/// `role · title`, or `title` alone for a pane with no name (#1409), for a [`Label`]: a message, a
/// confirm or a title. The board's row is `board::row_label`'s and its tile `board::tile_label`'s. The name goes
/// first and never stands in for the title. A shell's title is its window's name, which may be the
/// pane's own (#3064): that is said once.
pub fn role_title(role: &str, title: &str, dot: &str) -> String {
    if role.is_empty() || role == title {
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
/// [`words::safe`]: a secret would stand on the screen (claim 5), a TAB would split a `--rows` record, U+2028 or U+2029 would split
/// it for a reader that splits at every line break, and a bidi control in model-written text
/// would reorder the row (#453, #1887).
fn first_line(s: &str) -> String {
    let one = s.trim().lines().next().unwrap_or("");
    words::safe(one)
}

/// What the tail says, held as timestamps rather than ages: the ages move every
/// second, these do not, so only these are worth caching.
#[derive(Clone, Debug, Default, PartialEq)]
struct Facts {
    /// the newest tool call, and how it stands
    call: Option<words::Call>,
    call_end: words::End,
    /// when it was made, and whether it still has no result
    call_at: Option<SystemTime>,
    call_runs: bool,
    /// the API's error that ended the turn, `""` for none
    failed: String,
    /// the calls that have no result yet, and the commands among them, the oldest first
    open: Vec<words::Call>,
    commands: Vec<words::Command>,
    text: String,
    /// all of the text that `text` is the first line of
    said: String,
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
    question: Option<words::Asked>,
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

/// doing / said / asked and their ages, from the tail of the session transcript,
/// which `transcript::locate` finds under `roots` from `opt` (@cockpit_transcript), the session id
/// and the cwd. `asks` is @panestate_ask, the open asks. Returns the transcript's cwd, `""` when it has none, and the git trees
/// its tool calls reached with their ages (#462).
fn read_transcript(p: &mut Pane, opt: &str, asks: &str, roots: &[std::path::PathBuf]) -> (String, Vec<workdir::Recent>) {
    let Some(t) = transcript::locate(roots, opt, &p.sess, &p.path) else {
        return Default::default();
    };
    let path = t.to_string_lossy();
    let fa = read_facts(&path);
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
    let waits = words::waits(asks, fa.ask.is_some(), &fa.open);
    let shown = words::shown(&waits);
    if p.state == State::NeedsInput {
        (p.permit, p.waits) = (words::permit(shown), waits.clone());
    }
    if p.state == State::NeedsInput
        && let Some(q) = fa.ask.as_ref().filter(|a| !a.plan).and_then(transcript::question)
    {
        p.msg = q;
    } else if p.state == State::NeedsInput
        && let Some(q) = words::asked(&fa.open, shown)
    {
        p.msg = q;
    } else if p.state == State::NeedsInput && p.msg.is_empty() && shown.starts_with('/') {
        p.msg = "a permission".into();
    } else if p.state == State::Error && !fa.failed.is_empty() {
        p.msg = fa.failed;
    }
    p.ask_in = fa.ask.is_some().then(|| t.clone());
    (p.ask, p.question) = (fa.ask, fa.question);
    if p.state == State::NeedsInput
        && let Some(a) = p.ask.as_mut().filter(|a| a.plan)
    {
        let q = &mut a.questions[0];
        q.options = plan_answers(&p.id, &q.text).unwrap_or_default();
    }
    let takes = |a: &crate::ask::model::Ask| a.takes(p.ask_in.as_deref()) == crate::ask::answer::Open::Yes;
    p.answers = p.state == State::NeedsInput && p.ask.as_ref().is_some_and(takes);
    if p.state == State::Running {
        p.commands = fa.commands;
    } else if !matches!(p.state, State::Behind | State::NeedsInput) {
        p.behind.clear();
    }
    if !p.behind.is_empty() {
        p.tasks = fold::commands(&path, &p.id, &mut p.behind, sessions::now());
        // it may have found the start of one
        crate::behind::sort(&mut p.behind);
    }
    if let Some(c) = &fa.call {
        (p.kind, p.doing, p.doing_to) = (c.kind, c.text(fa.call_end), c.to.clone());
        (p.doing_more, p.doing_runs) = (c.more.clone(), fa.call_runs);
        p.doing_since = fa.call_at.and_then(age);
    }
    p.model = fa.model;
    p.ctx = fa.ctx;
    p.said = fa.text;
    p.said_all = fa.said;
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
pub struct Procs {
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

/// The children of process `pid` under `root`, from each of its threads' `children` files,
/// unsorted. `None` when its task folder or a children file cannot be read, as for a process that
/// ended during the read. The one read of a process's children, which [`proc_tree`] and
/// [`at_prompt`] take.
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
/// else one `ps` kept in `procs_t` for the next ask.
fn lineage(pid: &str, procs_t: &mut Option<Procs>) -> Vec<(String, String)> {
    let root = agents::proc_root();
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

/// [`clean_option!`] of an option named at run time.
pub(crate) fn clean_option_of(name: &str) -> String {
    clean_option!("@").replace('@', name)
}

/// #2673: whether the pane's spent mark ([`SPENT`]) names the claude in `@cockpit_claude_pid`, as
/// a tmux format, as a pid from an option is not trusted alone. A macro, so [`FIELDS`], a
/// `concat!` const, holds it too, and [`SPENT_MINE`] is the same text.
macro_rules! spent_mine {
    () => {
        "#{&&:#{@cockpit_claude_pid},#{m:* #{@cockpit_claude_pid},#{@cockpit_spent}}}"
    };
}

/// #2671: whether [`RESTARTED`] names the pane's process and that one runs: cockpit restarts the claude there, and
/// the new one has not said its start yet. As a tmux format, by a macro as [`spent_mine!`]. tmux 3.8 gives a dead pane no pid.
macro_rules! restarting {
    () => {
        "#{&&:#{==:#{@cockpit_restarted},#{pane_pid}},#{?pane_dead,0,1}}"
    };
}
pub(crate) use restarting;

/// The list-panes field [`runs_agent`] reads as `glob`: 1 when the pane's command's basename is
/// in `@cockpit_agents_glob`.
pub const GLOB_FIELD: &str = "#{?#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},1,0}";

/// Whether a pane runs an agent now, from its [`GLOB_FIELD`] as read and its command: the glob
/// names it, or the command is version-shaped, as a live claude renames itself. The poller's
/// scan asks it.
pub fn runs_agent(glob: &str, cmd: &str) -> bool {
    glob == "1" || version_shaped(&cmd_base(cmd))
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
/// (board.rs), counts no git time. A dir whose scan is still running then reads [`fleet::GIT_SLOW`] for its counts.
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
type CountFn = dyn Fn(&str, &str) -> fleet::Counted + Send + Sync;

impl GitScan {
    /// `work`: the [`fleet::Work`] that the board draws, in place of the `±` string that every other read prints. Only the
    /// board's reads wait for no scan.
    fn real(work: bool) -> Self {
        let count = move |root: &str, gitdir: &str| {
            if work {
                (String::new(), Some(Arc::new(fleet::work_of(root, gitdir))))
            } else {
                (fleet::stat_of(root, gitdir), None)
            }
        };
        GitScan {
            locate: Arc::new(fleet::probe),
            count: Arc::new(count),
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
    /// row reads [`fleet::GIT_SLOW`] for its counts, and its `due` is not read, as its
    /// dir is in flight
    counted: bool,
    facts: fleet::Facts,
    work: Option<Arc<fleet::Work>>,
}

#[derive(Default)]
struct GitCache {
    /// by path
    facts: HashMap<String, GitEntry>,
    /// each pane's state at the last fetch, by pane id
    seen: HashMap<String, State>,
    /// dirs met for the first time so far, the jitter's salt
    firsts: u64,
    /// dirs that a read asked facts for and that are not taken from `landed` yet
    flight: HashSet<String>,
    /// those of them whose scan has not started ([`GitCache::start`])
    todo: Vec<String>,
    /// what the scan threads found, by path, until a read takes it: a dir's loc,
    /// then its whole facts and how long its scan took, which replace the loc
    /// if no read took it yet; the condvar wakes a read waiting on them
    landed: Landed,
}

impl GitCache {
    /// Starts a scan of each dir in `todo`, on threads of their own: one diff scan per dir, so a slow one holds up no
    /// other, at most PARALLEL at a time, and one per dir across reads.
    fn start(&mut self, scan: &GitScan) {
        let todo = std::mem::take(&mut self.todo);
        if todo.is_empty() {
            return;
        }
        let (scan, landed) = (scan.clone(), Arc::clone(&self.landed));
        std::thread::spawn(move || {
            fleet::locate_then_count(&todo, &*scan.locate, &*scan.count, |d, got| {
                landed.0.lock().unwrap().insert(d.to_string(), got);
                landed.1.notify_all();
            });
        });
    }
}

/// Starts the git scans that this thread's last [`list_fleet`] left, as one with no `wait` starts none: the board calls it
/// once its rows are handed over, so no git holds them back.
pub fn start_git() {
    GIT.with(|c| c.borrow_mut().start(&GitScan::real(true)));
}

thread_local! {
    /// The git forks for a repo are worth paying every 10 s, not every tick, and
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
    GIT.with(|c| fill_git_at(&mut c.borrow_mut(), ps, &dirs, Instant::now(), wait, &GitScan::real(wait.is_zero())));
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
/// [`GIT_WAIT`] for a one-shot read. The board's has none, and starts none ([`start_git`]). A dir whose scan is
/// still running then keeps the facts it had. One with no counts yet reads
/// [`fleet::GIT_SLOW`], with its repo and branch once rev-parse answered and with no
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
            !c.flight.contains(*d)
                && c.facts
                    .get(*d)
                    .is_none_or(|e| now >= e.due || (e.flip && now.duration_since(e.at) >= GIT_FLIP_GAP))
        })
        .cloned()
        .collect();
    missing.sort();
    missing.dedup();
    let start = Instant::now();
    c.flight.extend(missing.iter().cloned());
    c.todo.extend(missing.iter().cloned());
    if !wait.is_zero() {
        c.start(scan);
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
        let (facts, work, took) = match got {
            fleet::Landing::Done(facts, work, took) => (facts, work, took),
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
                        work: None,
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
                work,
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
                (loc, fleet::GIT_SLOW.into(), root)
            }
        };
        p.work = c.facts.get(d).and_then(|e| e.work.clone());
        p.dir = d.clone();
    }
}

/// A pane's name, set on purpose by [`crate::name`] and only with `-p` (#1408).
pub(crate) const ROLE: &str = "@cockpit_role";

/// One pane as the names' rule reads it: its name, empty when it has none, and its project
/// ([`fleet::project_at`]) by the folder its program was started in. A claude's work folder follows each
/// `cd`, and a pane's address must not (#3110).
pub(crate) struct NamedPane {
    pub id: String,
    pub name: String,
    pub project: Option<String>,
}

/// #1408: each pane with its own name, its `@cockpit_role`, in tmux's order. Each
/// pane's options are read with `show-options -p`, all in one tmux call: a format reads the window's
/// value for a pane with none, and a server's ahead of the pane's own. No name argument, as in
/// [`options_and_reads`], whose rule the answer is read by ([`records`]) with the pane's id ahead of
/// the option's name: a line tmux cut is read again ([`reread`]) and then an error, never a pane
/// with no name. A pane with no option of its own, or gone since the list, prints nothing. The ids
/// are [`pane_listing`]'s, so a pane in more than one session is named once (#3046). `Err` says why
/// there is no answer.
pub(crate) fn pane_names() -> Result<Vec<NamedPane>, String> {
    let fields = format!("#{{pane_id}}{SEP}{}", blank_us("#{s/\n/ /:pane_current_path}"));
    let rows = pane_listing("named panes", &fields, SEP).map_err(listing_why)?;
    let (ids, dirs): (Vec<&str>, Vec<&str>) = rows.iter().map(|r| r.split_once(SEP).unwrap_or((r, ""))).unzip();
    let mut argv: Vec<String> = vec![];
    for id in &ids {
        if !argv.is_empty() {
            argv.push(";".into());
        }
        let rec = format!("{}{READ_END}", option_record(&format!("{id} #{{option_name}}")));
        argv.extend(["show-options", "-pq", "-t", id, "-F", rec.as_str()].map(String::from));
    }
    // no pane, no call: tmux with no command at all is new-session
    if argv.is_empty() {
        return Ok(vec![]);
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let keys: Vec<String> = ids.iter().map(|id| format!("{id} {ROLE}")).collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let parse = |out: &str| match records(out, &keys) {
        // no pane has an option of its own
        Err(RecordFault::Empty) => Ok(vec![]),
        Err(RecordFault::Cut) => Err(Parsed::Cut(cut_words("read of the panes' names"))),
        Err(RecordFault::Stray(line)) => Err(Parsed::Bad(format!("tmux gave a second name: {line:?}"))),
        Ok(names) => Ok(names),
    };
    let (names, _) = reread(&argv, "pane names", None, parse).map_err(|e| match e {
        Reread::Cut(why) => why,
        e => listing_why(e),
    })?;
    let panes = ids.iter().zip(dirs).enumerate().map(|(i, (id, dir))| NamedPane {
        id: id.to_string(),
        name: names.get(i).cloned().unwrap_or_default(),
        project: fleet::project_at(dir),
    });
    Ok(panes.collect())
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

/// [`agents_read`]'s refusal.
pub const AGENTS_UNREAD: &str = "tmux did not answer the read of the agent list, @cockpit_agents_glob";

/// #2056: the agent list names a command, for a caller that must refuse while it names none, as
/// on a server cockpit.tmux has not loaded. [`agentish`] then names only a version-shaped command
/// an agent's, so a claude whose hooks set no @panestate, and whose pane shows no version-shaped
/// name, is not seen. An unread list is [`agents_read`]'s to refuse, which its caller asks first.
/// [`agents_paid`]'s, the layout save's ([`layout_panes`]) and `cockpit-tui resume`'s (#2066). The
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
    // (scripts/lib/statusbar.conf), which holds the order: its description (#3064), its
    // session's title, its folder's name
    concat!("\u{1f}", clean_option!("E:@cockpit_agent_name")),
    // #448: JobSess the bound job's session, the poller's; the session of a pane that has none
    concat!("\u{1f}", clean_option!("@cockpit_job_session")),
    // #1343: Cwd the cwd the hooks saw last, which agent-state writes with @cockpit_dir. Last,
    // so no reader of Subs to JobSess moves.
    concat!("\u{1f}", clean_option!("@cockpit_cwd")),
    // #1409: Role the pane's name, which cockpit-tui name sets with -p. A format reads a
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
    // #2673: Spent auto mode's spent mark (SPENT), only while it names the claude in
    // @cockpit_claude_pid, which tmux tests here (spent_mine). Last, so no reader of Subs to
    // PollErr moves.
    concat!("\u{1f}#{?", spent_mine!(), ",", clean_option!("@cockpit_spent"), ",}"),
    // #2976: ClaudePid the claude the hooks named, `<pid>:<start>`. Last, so no reader of Subs to
    // Spent moves.
    concat!("\u{1f}", clean_option!("@cockpit_claude_pid")),
    // #3009: AgentCmd the command tmux named the pane by when a claude's hooks wrote what it holds.
    // Last, so no reader of Subs to ClaudePid moves.
    concat!("\u{1f}", clean_option!("@cockpit_agent_cmd")),
    // #3064: RoleBy, 1 when an agent set Role ([`crate::name::BY`]) and 2 when cockpit gave it (#3112), for a
    // layout save. Last, so no reader of Subs to AgentCmd moves.
    "\u{1f}#{?#{@cockpit_role_by},#{?#{@cockpit_role_auto},2,1},}",
    // #3064: Desc the pane's description, for a layout save. Last, so no reader of Subs to RoleBy moves.
    concat!("\u{1f}", clean_option!("@cockpit_desc")),
    // #3064: Restarting, 1 while [`restarting!`]. Last, so no reader of Subs to Desc moves.
    concat!("\u{1f}#{?", restarting!(), ",1,}"),
    // #3062: Panel what the pane's open panel does ([`crate::panel::app::App::sign`]). Last, so no
    // reader of Subs to Restarting moves.
    concat!("\u{1f}", clean_option!("@cockpit_panel")),
    // #3064: Beside, 1 for a pane behind the active one of a window tmux names: Name then says what the active
    // one is, not this one. Last, so no reader of Subs to Panel moves.
    "\u{1f}#{?#{&&:#{automatic-rename},#{!:#{pane_active}}},1,}",
    // #3112: DescAuto, 1 when cockpit gave Desc, for a layout save. Last, so no reader of Subs to Beside moves.
    "\u{1f}#{?#{@cockpit_desc_auto},1,}",
    // #3281: Ask the open asks, each `<subagent>/<tool>|`, which the hooks write. Last, so no
    // reader of Subs to DescAuto moves.
    concat!("\u{1f}", clean_option!("@panestate_ask")),
    // Turn, Behind, Quiet and Opened the turn's times, what still runs behind it, since when it is quiet and when the pane was opened
    // ([`crate::behind`]). Last, so no reader of Subs to Ask moves.
    concat!("\u{1f}", clean_option!("@cockpit_turn")),
    concat!("\u{1f}", clean_option!("@cockpit_behind")),
    concat!("\u{1f}", clean_option!("@cockpit_quiet")),
    concat!("\u{1f}", clean_option!("@cockpit_opened")),
    // Unseen the end of the person's turn whose answer they have not looked at (#3482)
    concat!("\u{1f}", clean_option!("@cockpit_unseen")),
    // how many messages of other agents wait unread, and whether the claude there now has a mod that takes wakes (crate::msg)
    concat!("\u{1f}", clean_option!("@cockpit_unread")),
    concat!("\u{1f}", crate::msg::mod_loaded!()),
    // SessionNum the number that the go keys give the session (#3287). Last, so no reader before it moves.
    concat!("\u{1f}", clean_option!("@cockpit_num")),
    // Pr what the pane's status line said last of its branch's pull request ([`pull::PR`]). Last, so no reader before it moves.
    concat!("\u{1f}", clean_option!("@cockpit_pr")),
    // Numbers the numbers its claude named ([`numbers::NUMBERS`]). Last, so no reader before it moves.
    concat!("\u{1f}", clean_option!("@cockpit_numbers")),
    // AskGithub whether the board asks GitHub, the global @cockpit_board_github ([`github::on`]). Last, so no reader before it moves.
    concat!("\u{1f}", clean_option!("@cockpit_board_github")),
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
    Spent,
    ClaudePid,
    AgentCmd,
    RoleBy,
    Desc,
    Restarting,
    Panel,
    Beside,
    DescAuto,
    Ask,
    Turn,
    Behind,
    Quiet,
    Opened,
    Unseen,
    Unread,
    Mail,
    SessionNum,
    Pr,
    Numbers,
    AskGithub,
}

impl Field {
    /// The field's place in a FIELDS row.
    pub const fn i(self) -> usize {
        self as usize
    }
}

const _: () = assert!(Field::AskGithub.i() + 1 == FIELDS_N, "Field names every FIELDS slot, in order");

/// #1248, #3062: `1` for every pane but cockpit's own (`@cockpit_own`, scripts/lib/statusbar.conf):
/// the first field of [`pane_listing`]'s rows, not a `list-panes -f` filter, which tmux expands
/// apart from the row, so a filter its time limit cut would drop the row whole (#2700, #2718), and
/// the test of `panestate`'s agent sum.
pub const NOT_OWN: &str = "#{?#{E:@cockpit_own},0,1}";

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
    list_fleet(GIT_WAIT, Reads { subs: true, said: false })
        .map(|f| f.panes)
        .map_err(|e| match e {
            ReadFail::Call { .. } => UNREACHABLE.to_string(),
            ReadFail::Listing(why) => why,
        })
}

/// What [`list_fleet`] reads of each agent beside its row.
#[derive(Clone, Copy)]
pub struct Reads {
    /// Its subagent files ([`fill_subs`]). The board's fetch leaves them to its subagent thread (#2876).
    pub subs: bool,
    /// Its words of this turn ([`said_now`]), which the board's frame and the panel's `/doing` show.
    pub said: bool,
}

/// One fleet read ([`list_fleet`]).
#[derive(Default)]
pub struct Fleet {
    pub panes: Vec<Pane>,
    /// #1738: why the agent view cannot poll, `@cockpit_poll_err` (docs/reference/states.md);
    /// "" while it is unset
    pub poll_err: String,
    /// Whether the board asks GitHub ([`github::on`])
    pub github: bool,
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

/// `list_panes`, plus `@cockpit_poll_err` off the same read ([`Fleet`]), off
/// the one pane listing ([`pane_listing`], #2718). A list-panes call that fails gives the
/// [`ReadFail::Call`] that names it, `list-panes` (#2378), and a listing tmux cut at each read
/// gives [`ReadFail::Listing`], as a row cut short would leave its pane out. `wait` is how long it
/// waits for the git scans it starts ([`fill_git_at`]): the board passes none, starts them itself ([`start_git`]), and
/// its next read takes what lands. The fleet holds how long each part took ([`Parts`]), its previews none.
pub fn list_fleet(wait: Duration, reads: Reads) -> Result<Fleet, ReadFail> {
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
    // #1738: the global every row holds; none with no row
    let mut poll_err = "";
    let mut github = false;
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
        github = github::on(f[Field::AskGithub.i()]);
        let Some((mut p, live_by)) = row_pane(&f, &mut procs_t, true) else {
            continue;
        };
        log_ended_flip(&p, live_by);
        let named = !p.sess.is_empty();
        if !named && !p.other {
            p.sess = find_session(&p.pid, &mut procs_t);
        }
        // An agent that names no claude, with none of cockpit's hooks or with the @cockpit_session that an ended
        // one left in the pane: the session found for it is what it runs. Until the answer is there the row says so
        if p.holds.is_empty() && !p.ended && !p.other {
            p.holds = if named {
                find_session(&p.pid, &mut procs_t)
            } else {
                p.sess.clone()
            };
            p.looks = p.holds.is_empty() && agents::asking(&lineage(&p.pid, &mut procs_t));
        }
        dirs.push(work_candidates(&mut p, &f, &roots));
        if reads.said && !p.other {
            p.said_now = said_now(&p, named, &f, &roots);
        }
        if !p.other {
            if accounts.len() > 1 {
                (p.account, p.account_more) = named_account(&f, &accounts, p.ended);
            }
            // #3254: the reading is the login's, so a billed pane shows none
            p.allow = unsentinel(f[Field::Bill.i()])
                .is_empty()
                .then(|| allowance(f[Field::Allowance.i()]))
                .flatten();
            p.spent = spent_live(f[Field::Spent.i()], sessions::now());
        }
        fill_subs(&mut p, &f, &roots, reads.subs);
        ps.push(p);
    }
    parts.rows = spent(at);
    skipped_rows("fleet list-panes", skipped);
    // #492: the answer comes later, from a thread of its own; this fetch never waits on it
    agents::flush();
    fill_git(&mut ps, &dirs, wait);
    name_messages(&mut ps);
    ps.sort_by_key(|p| p.state);
    parts.options = OPTION_TIME.get().saturating_sub(start.1);
    Ok(Fleet {
        panes: ps,
        poll_err: poll_err.to_string(),
        github,
        parts,
    })
}

/// What `p` said last in its newest turn, off its FIELDS row `f`: empty when nothing, `None` when that isn't known.
/// `named` is whether its hooks named its session.
fn said_now(p: &Pane, named: bool, f: &[&str], roots: &[std::path::PathBuf]) -> Option<String> {
    match transcript::locate(roots, f[Field::Transcript.i()], &p.sess, &p.path) {
        Some(t) => fold::said_since(&t.to_string_lossy(), p.turn.0, TAIL_MAX),
        // one that never got a prompt has no turn and no transcript yet
        None => (named && f[Field::Turn.i()].is_empty()).then(String::new),
    }
}

/// #3281: a message to an address, which holds the process of the claude that gets it, says that agent's name.
/// One whose claude has ended is not named, as another process may have its number now.
fn name_messages(ps: &mut [Pane]) {
    for i in 0..ps.len() {
        let to = std::mem::take(&mut ps[i].doing_to);
        let it = |p: &&Pane| !p.ended && p.claude.split(':').next() == Some(to.as_str());
        let Some(p) = ps.iter().find(it).filter(|_| !to.is_empty()) else {
            continue;
        };
        ps[i].doing = words::named(&ps[i].doing, &p.called());
    }
}

/// The conversation that the claude which the hooks of FIELDS row `f` named still runs: the pane's
/// @cockpit_session while that claude has not ended ([`agents::claude_ended`]), also when another program is in
/// front of it. SessionEnd keeps the id and unsets the claude, so such a pane runs none. The one rule for words
/// that wait for a conversation ([`crate::kept::aged`]): the board's ([`Pane::holds`]) and the panel's
/// ([`conversations`]).
fn conversation(f: &[&str]) -> Option<String> {
    let (id, named) = (unsentinel(f[Field::Sess.i()]), f[Field::ClaudePid.i()]);
    let runs = !named.is_empty() && !agents::claude_ended(named, f[Field::AgentCmd.i()], f[Field::Pid.i()]);
    (runs && crate::board::is_session_id(&id)).then_some(id)
}

/// The conversations that run in any pane ([`conversation`]), off the one pane listing, which reads a cut answer
/// again. None, with a log line, when tmux gave no whole listing: nobody can say then what runs.
pub(crate) fn conversations() -> Option<Vec<String>> {
    let rows = pane_listing("conversations", FIELDS, SEP).map_err(|e| log(&listing_why(e))).ok()?;
    let rows = rows.iter().map(|l| l.split(SEP).collect::<Vec<_>>());
    Some(rows.filter(|f| f.len() >= FIELDS_N).filter_map(|f| conversation(&f)).collect())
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
    let ended_now = || agents::claude_ended(f[Field::ClaudePid.i()], f[Field::AgentCmd.i()], f[Field::Pid.i()]);
    // #3009: docker's claude is no process of the pane's tree, so its command there stands for it
    let mut in_tree = || {
        lineage(f[Field::Pid.i()], procs_t).iter().any(|(_, c)| agentish(c)) || agents::sandboxed(f[Field::ClaudePid.i()]) && !ended_now()
    };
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
    // a caller that skips `ended` has no tree verdict of a marked pane
    let other = (live || !want_ended) && other_in_front(f);
    // a claude stopped behind another agent may still wait for an answer; one that ended does not
    let state = match State::from(raw.as_str()) {
        s if !other => s,
        State::NeedsInput if !ended_now() => State::NeedsInput,
        _ => State::Unknown,
    };
    let msg = unsentinel(f[Field::Msg.i()]);
    // what the claude's hooks wrote, which is not another agent's
    let own = |s: String| if other { String::new() } else { s };
    let waits = words::waits(f[Field::Ask.i()], false, &[]);
    // #448: a viewer bound to a background job runs no hook, so it has no session
    // of its own; the job's, which the poller records, finds the job's transcript
    let sess = match own(unsentinel(f[Field::Sess.i()])) {
        s if s.is_empty() => f[Field::JobSess.i()].to_string(),
        s => s,
    };
    let gone = want_ended && ended(&raw, live, listed == Some(true));
    let p = Pane {
        id: f[Field::Id.i()].into(),
        wher: f[Field::Wher.i()].into(),
        name: f[Field::Name.i()].into(),
        cmd: f[Field::Cmd.i()].into(),
        state,
        title: own(unsentinel(f[Field::Title.i()])),
        msg: match state {
            // a request writes no words, so with none the wait may be of the agent in front
            State::NeedsInput if other && !msg.is_empty() => format!("claude, stopped behind it: {msg}"),
            _ => own(msg),
        },
        // a job is seen through its viewer, which names no claude: the job's session stands for it while the row
        // has not ended. Never the pane's @cockpit_session with no claude named, which an ended one left there.
        // `list_fleet` adds the session it finds for an agent with none of cockpit's hooks
        holds: conversation(f).unwrap_or_else(|| if gone { String::new() } else { f[Field::JobSess.i()].into() }),
        sess,
        claude: agents::named_now(f[Field::ClaudePid.i()], f[Field::AgentCmd.i()], f[Field::Pid.i()]).into(),
        claude_cmd: f[Field::AgentCmd.i()].into(),
        path: f[Field::Path.i()].into(),
        pid: f[Field::Pid.i()].into(),
        review: unsentinel(f[Field::Review.i()]),
        panel: f[Field::Panel.i()].into(),
        queued: unsentinel(f[Field::Queued.i()]),
        win: f[Field::Win.i()].into(),
        ended: gone,
        // a pane title, so untrusted: control and bidi characters go
        job: crate::pick::clean(f[Field::Job.i()]).trim().to_string(),
        // the title and the folder the hooks wrote are the claude's
        agent_name: if other {
            folder_of(&workdir::choose(&other_candidates(f)).dir)
        } else {
            name_of(f[Field::AgentName.i()])
        },
        role: role_of(f),
        desc: crate::pick::clean(f[Field::Desc.i()]).trim().to_string(),
        turn: crate::behind::turn(&own(f[Field::Turn.i()].into())),
        behind: match state {
            State::Behind => crate::behind::newest(f[Field::Behind.i()]),
            State::Running | State::NeedsInput => {
                use crate::behind::Kind;
                let mut all = crate::behind::newest(&own(f[Field::Behind.i()].into()));
                all.retain(|b| matches!(b.kind, Kind::Shell | Kind::Monitor | Kind::Workflow | Kind::More));
                if all.first().is_some_and(|b| b.kind == Kind::More) {
                    all.clear();
                }
                all
            }
            _ => Vec::new(),
        },
        quiet_at: (state == State::Running).then(|| f[Field::Quiet.i()].parse().ok()).flatten(),
        opened: f[Field::Opened.i()].parse().ok(),
        unseen: f[Field::Unseen.i()].parse().ok(),
        unread: f[Field::Unread.i()].parse().unwrap_or(0),
        wakes: f[Field::Mail.i()] == "1",
        session_num: f[Field::SessionNum.i()].parse().ok(),
        pr: pull::Said::parse(f[Field::Pr.i()]),
        numbers: numbers::Numbers::parse(f[Field::Numbers.i()]),
        permit: waits.first().is_some_and(words::Wait::permit),
        waits: if state == State::NeedsInput { waits } else { Vec::new() },
        own_key: f[Field::CfgUnseen.i()] == crate::panestate::LOGIN_MARK && runs_now(f),
        other,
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
///
/// #2976: behind another agent the folder the hooks and the transcript saw is the claude's, so only
/// one set by hand and the pane's own cwd count, and no transcript is read.
fn work_candidates(p: &mut Pane, f: &[&str], roots: &[std::path::PathBuf]) -> Candidates {
    if p.other {
        return other_candidates(f);
    }
    let (transcript_cwd, active) = read_transcript(p, f[Field::Transcript.i()], f[Field::Ask.i()], roots);
    Candidates {
        transcript_cwd,
        active,
        pane_cwd: p.path.clone(),
        ..row_options(f)
    }
}

/// #2976: the work dir's candidates of another agent than Claude Code, off its FIELDS row `f`: a
/// folder set by hand and the pane's cwd.
fn other_candidates(f: &[&str]) -> Candidates {
    Candidates {
        pane_cwd: f[Field::Path.i()].into(),
        hook_cwd: String::new(),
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
    // #2976: a claude's subagents are not another agent's
    if p.other {
        return;
    }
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

/// #1601: the account in `listed` whose folder the claude that the hooks of a pane last named uses, off a FIELDS row's
/// @cockpit_cfg (Field::Cfg). `?` where the hooks saw no folder (Field::CfgUnseen). None for a pane they recorded none
/// for: [`recorded`]. It says nothing of who pays ([`login_of`]), nor whether that claude still runs, so an act that must not
/// happen while a claude uses the folder asks this ([`agents_in`]).
fn uses(f: &[&str], listed: &[(String, std::path::PathBuf)]) -> Option<String> {
    recorded(f)
        .then(|| accounts::name_of(listed, f[Field::Cfg.i()], cfg_unseen(f[Field::CfgUnseen.i()])))
        .flatten()
}

/// The account in `listed` that the claude in a pane logs in to, off its FIELDS row: that of the folder it [`uses`], while the
/// claude the hooks named is the one that runs there ([`runs_now`]). `?` for one with a key or token of its own (#3408).
fn login_of(f: &[&str], listed: &[(String, std::path::PathBuf)]) -> Option<String> {
    runs_now(f).then(|| login_on_record(f, listed)).flatten()
}

/// [`login_of`] of the claude the hooks last named, whether it runs or not.
fn login_on_record(f: &[&str], listed: &[(String, std::path::PathBuf)]) -> Option<String> {
    let own = f[Field::CfgUnseen.i()] == crate::panestate::LOGIN_MARK;
    uses(f, listed).map(|n| if own { accounts::UNSEEN.into() } else { n })
}

/// Whether the hooks recorded a claude for the pane of a FIELDS row: one @panestate (Field::State) marks, or, with
/// @panestate unset as the hooks leave it for `off` (SessionStart, SessionEnd, idle_prompt), `interrupted` and
/// `input-ended`, a pane whose claude session runs (Field::Cmd, Field::State and Field::Sess, [`session_runs`], #2013,
/// #2039). Each row here passed [`row_pane`], whose agent test is the rule's own, @panestate set, an agentish command or an
/// agent in the process tree, so the rule is asked with `tree` true (#2050). A claude behind a wrapper, whose pane runs a
/// shell, is none while @panestate is unset.
fn recorded(f: &[&str]) -> bool {
    !unsentinel(f[Field::State.i()]).is_empty()
        || session_runs(f[Field::Cmd.i()], f[Field::State.i()], true, false, &unsentinel(f[Field::Sess.i()]))
}

/// #3408: whether the claude that the record of a FIELDS row is of runs in its pane now, and no other. The hooks name it by
/// its process (Field::ClaudePid), and a SessionEnd takes the name off but leaves the folder. With none named it runs only as
/// the process that cockpit itself started there and no hook has spoken for (Field::Restarting), as of an account with no
/// cockpit hooks. One in a sandbox has no process here, so [`agents::claude_ended`] answers for it. One that is not in front
/// runs still, behind an editor it opened, but where a claude is in front that is another one.
fn runs_now(f: &[&str]) -> bool {
    let (named, stored, pane) = (f[Field::ClaudePid.i()], f[Field::AgentCmd.i()], f[Field::Pid.i()]);
    if f[Field::Restarting.i()] == "1" {
        return true;
    }
    if agents::sandboxed(named) {
        return !agents::claude_ended(named, stored, pane);
    }
    match named_front(named) {
        Ok(()) | Err(NotFront::Unread) => true,
        Err(NotFront::Behind) => !agentid::is_claude(f[Field::Cmd.i()], true),
        Err(NotFront::Unnamed | NotFront::Ended) => false,
    }
}

/// #3408: what the board says of the account that pays for a FIELDS row's agent: its name ([`account_of`]) and its email, or
/// [`accounts::UNSEEN`] and why nobody can tell. One that `ended` has the account it had, and none where that is not known.
fn named_account(f: &[&str], listed: &[(String, std::path::PathBuf)], ended: bool) -> (Option<String>, String) {
    let bill = unsentinel(f[Field::Bill.i()]);
    let login = if ended { login_on_record(f, listed) } else { login_of(f, listed) };
    let name = login.and_then(|l| billed(l, &bill, listed)).filter(|n| n != accounts::UNSEEN);
    if let Some((name, dir)) = name.and_then(|n| listed.iter().find(|(l, _)| *l == n)) {
        return (Some(name.clone()), accounts::email(name, dir));
    }
    if ended {
        return (None, String::new());
    }
    let why = match f[Field::CfgUnseen.i()] {
        _ if !(recorded(f) && runs_now(f)) => "Claude has not told cockpit its folder yet. Send it a prompt".into(),
        _ if !bill.is_empty() && !listed.iter().any(|(n, _)| *n == bill) => {
            format!("it bills {}, which is no account here", accounts::shown(&bill))
        }
        crate::panestate::LOGIN_MARK => "Claude was started with a key or token of its own".into(),
        crate::panestate::SCRUB_MARK => "Claude Code hides its folder from cockpit".into(),
        crate::panestate::CFG_BAD_MARK => "its folder's name has a character that cockpit can't keep".into(),
        _ => match f[Field::Cfg.i()] {
            "" => "its folder ~/.claude can't be read".into(),
            dir => format!("its folder {} is no account here", crate::store::home_path(dir)),
        },
    };
    (Some(accounts::UNSEEN.into()), crate::pick::clean(&why))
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

/// Whether an answer came on the login a pane's payload has limits of ([`RL_FROM`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// None since the bill last changed.
    None,
    /// One that a status line before this one has filed: this one only draws it again.
    Seen,
    /// One that no status line has filed yet ([`newer`]).
    New,
}

/// #3238: who pays for the claude whose status line runs, and so whose limits its payload has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Payer {
    /// Nobody knows: the pane's record was not read whole, or its bill names no account.
    Unknown,
    /// The account the claude is logged in to. It has a `name` with two accounts or more, once the
    /// hooks recorded this claude's folder. The payload's limits are its own by an answer since the bill
    /// last changed ([`RL_FROM`], #3254).
    Login { name: Option<String>, answer: Answer },
    /// The account the account mod bills (#1817). No run has shown whose limits the payload has then.
    Billed(String),
}

impl Payer {
    /// The options [`Payer::of`] reads, in its order.
    pub(crate) const OPTIONS: [&str; 7] = [
        "@cockpit_claude_pid",
        "@cockpit_session",
        "@cockpit_cfg",
        "@cockpit_cfg_unseen",
        "@cockpit_bill",
        "@cockpit_pool",
        RL_FROM,
    ];

    /// The payer for the claude of session `sid` off `read`, its pane's [`Payer::OPTIONS`], `None` when
    /// tmux did not give them whole, as a folder or a bill that was cut reads as unset. The name is
    /// [`account_of`]'s, by the same [`accounts::name_of`] and [`billed`]. Where [`login_of`] asks whether the
    /// hooks recorded the pane's claude, a status line knows more, its own session: until the
    /// SessionStart hook wrote that id, and the folder in the same call, the record is of the claude before or of none.
    /// A resume after a crash has the same id, so a record whose claude has ended is not its own either.
    /// `line` is the payload's own mark, [`RL_FROM`]'s text with no [`RL_OWN`], or `-` with no time spent on answers.
    pub(crate) fn of(sid: &str, line: &str, read: Option<[&str; 7]>) -> Payer {
        let Some([claude, session, cfg, unseen, bill, pool, mark]) = read else {
            return Payer::Unknown;
        };
        // the mark is set next, so this is said once for a claude and once more after a change of the bill
        if bill.is_empty() && mark.is_empty() && line == "-" {
            log("status line: no limits: Claude Code's payload has no cost.total_api_duration_ms, which says whose they are");
        }
        let ended = agents::split_key(claude).is_some() && !agents::alive(claude);
        let mine = crate::board::is_session_id(sid) && session == sid && !ended;
        let listed = accounts::read_with(&|| Ok(pool.to_string())).map_or(vec![], |r| r.accounts);
        let login = (mine && listed.len() > 1)
            .then(|| accounts::name_of(&listed, cfg, no_login(unseen)))
            .flatten();
        if bill.is_empty() {
            return Payer::Login {
                name: login.filter(|n| n != accounts::UNSEEN),
                answer: match mark.strip_prefix(RL_OWN) {
                    last if newer(last.unwrap_or(mark), line) => Answer::New,
                    Some(_) => Answer::Seen,
                    None => Answer::None,
                },
            };
        }
        login.and_then(|l| billed(l, bill, &listed)).map_or(Payer::Unknown, Payer::Billed)
    }

    /// Whether the payload's limits are the login's own.
    pub(crate) fn limits(&self) -> bool {
        matches!(
            self,
            Payer::Login {
                answer: Answer::Seen | Answer::New,
                ..
            }
        )
    }

    /// Whether they are those of an answer that no status line has filed before.
    pub(crate) fn new_limits(&self) -> bool {
        matches!(self, Payer::Login { answer: Answer::New, .. })
    }

    /// The account's name, when it is known and there is more than one.
    pub(crate) fn name(&self) -> Option<&str> {
        match self {
            Payer::Unknown => None,
            Payer::Login { name, .. } => name.as_deref(),
            Payer::Billed(n) => Some(n),
        }
    }
}

/// Whether `mark`, the hooks' @cockpit_cfg_unseen (Field::CfgUnseen), says they saw no config dir,
/// so the default is not assumed (#1601): `1` when the env scrub hid it, `bad` when it holds a
/// control character (crate::panestate's SCRUB_MARK and CFG_BAD_MARK, #1996). [`no_login`]'s and
/// [`session_cfg`]'s.
fn cfg_unseen(mark: &str) -> bool {
    matches!(mark, crate::panestate::SCRUB_MARK | crate::panestate::CFG_BAD_MARK)
}

/// Whether `mark` says that the dir the hooks recorded does not name the account that the claude logs in to: they saw none
/// ([`cfg_unseen`]), or the claude has a key or token of its own (#3408).
fn no_login(mark: &str) -> bool {
    cfg_unseen(mark) || mark == crate::panestate::LOGIN_MARK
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
/// #2048, #2860), with [`row_pane`]'s verdict as `tree` (#2159). And `cockpit-tui panes`' runs
/// field ([`crate::panes`], #1719), with `tree` false, as that listing reads no process tree.
/// `wrapped` is a claude the layout read found first among the agents in the pane's tree, behind
/// a wrapper that tmux names the pane by ([`tree_claude`], #2169), or agents it cannot choose
/// among (#2969), whose pane the save keeps with why. The list of what a session used (`used_list.rs`)
/// passes whether the claude that the hooks named still runs. The other callers pass false.
pub(crate) fn session_runs(cmd: &str, panestate: &str, tree: bool, wrapped: bool, session: &str) -> bool {
    let agent = marked_or_agentish(panestate, cmd) || tree;
    (agentid::is_claude(cmd, agent) || agent && wrapped) && crate::board::is_session_id(session)
}

/// #2974: whether the session that the pane of FIELDS row `f` holds is not that of the claude that
/// runs there as process `front`: the hooks named none, or one that ended, or one in another process
/// group, as a launcher and its claude share theirs (#2984). One in a sandbox has no process here to
/// compare, so its session is the pane's until it ends, or `front` runs in none (#3009).
fn others_session(f: &[&str], front: &str) -> bool {
    let (named, stored, pane) = (f[Field::ClaudePid.i()], f[Field::AgentCmd.i()], f[Field::Pid.i()]);
    if agents::sandboxed(named) {
        return !agents::apart(front, pane) || agents::claude_ended(named, stored, pane);
    }
    let group = |pid: &str| {
        let stat = std::fs::read_to_string(agents::proc_root().join(pid).join("stat")).ok()?;
        agents::stat_field(&stat, 2).map(String::from)
    };
    !agents::split_key(named).is_some_and(|(pid, _)| agents::alive(named) && group(pid).is_some_and(|g| group(front) == Some(g)))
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
        doing: p.does(),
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
    /// and the claude is its tree's ([`tree_claude`]). `None` with no wrapper,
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
    /// #2974: `claude_session`, `cfg` and `resume_dir` are not those of the claude whose argv `runs`
    /// holds ([`others_session`]), as with two claudes in one shell and the older one back in front,
    /// until its next prompt. An argv that resumes that session is its own. Never for a pane that holds no
    /// session id, as there is none to take for another agent's.
    pub other_named: bool,
    /// #3037: its claude runs in a sandbox ([`agents::apart`]), which a resume starts it without
    pub apart: bool,
    /// `@cockpit_cfg`, the config dir the hooks saw, empty for Claude Code's default (#1601).
    /// `None` when they recorded none for the pane's session: it holds no session id, or they
    /// marked the dir unseen, as they do for a dir with a control character
    /// (docs/reference/states.md). [`session_cfg`] decides it (#2003).
    pub cfg: Option<String>,
    /// `@cockpit_role`, the pane's own name (#1408), cleaned as the board shows it, empty for one cockpit gave (#3112)
    pub role: String,
    /// #3064: an agent set `role`, not the user
    pub role_agent: bool,
    /// #3064: its description, empty when it has none or cockpit gave it (#3112)
    pub desc: String,
    /// The numbers the claude named with it
    pub numbers: Option<numbers::Numbers>,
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

/// Every pane but cockpit's own, for a layout save and `resume`, and how many it left out,
/// off [`slot_listing`]. `Err` says tmux cut the listing at each read, or names the read that
/// failed, or an agent list that is empty ([`agents_named`], #2066): without the list, a claude
/// with no @panestate would be saved as a shell.
pub fn layout_panes() -> Result<(Vec<LayoutPane>, usize), Unlisted> {
    let rows = slot_listing("layout listing", FIELDS, SEP).map_err(|e| match e {
        Reread::Cut(_) => Unlisted::Cut,
        Reread::Tmux(_) => Unlisted::Failed(UNREACHABLE.into()),
        Reread::Bad(why) => Unlisted::Failed(why),
    })?;
    agents_read().map_err(|e| Unlisted::Failed(e.into()))?;
    agents_named().map_err(|e| Unlisted::Failed(e.into()))?;
    Ok(layout_rows(&rows))
}

/// [`layout_panes`]' parse of [`slot_listing`]'s `rows`. A row that opens with a pane id but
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
    let tree = if agent && !agentid::claude_cmd(f[Field::Cmd.i()]) {
        tree_claude(f[Field::Pid.i()], procs_t)
    } else {
        TreeClaude::None
    };
    let wrapped = tree != TreeClaude::None;
    let mut read = None;
    let (runs, wrapper, shell_env) = match (&tree, crate::panel::capture::window_kind(f[Field::Cmd.i()], agent)) {
        (TreeClaude::One(pid, _) | TreeClaude::Guess(pid), _) => {
            read = Some(pid.clone());
            (Runs::Claude(claude_argv_at(pid)), wrapper_of(f[Field::Pid.i()], pid), None)
        }
        // #2969: saved with why, so a plan and a restore say it, and never as a shell
        (TreeClaude::CannotTell(why), _) => (Runs::Claude(None), Some(Err((*why).into())), None),
        // #1691: the pane's session id was read from tmux before the job, so when a new claude
        // starts in between, its argv is taken for the old session's
        (TreeClaude::None, "claude") => {
            let job = fg_job(f[Field::Pid.i()]);
            let env = shell_env_of(f[Field::Pid.i()], job.as_deref());
            let argv = job.as_deref().and_then(claude_argv_at);
            read = job;
            (Runs::Claude(argv), None, Some(env))
        }
        (TreeClaude::None, "ssh") if is_ssh(f[Field::Cmd.i()]) => (Runs::Ssh(ssh_argv(f[Field::Pid.i()])), None, None),
        _ => (Runs::Other, None, None),
    };
    let id = unsentinel(f[Field::Sess.i()]);
    let resumes = matches!(&runs, Runs::Claude(Some(argv)) if !id.is_empty() && argv.contains(&id));
    let apart = read.as_ref().is_some_and(|pid| agents::apart(pid, f[Field::Pid.i()]));
    // a pane that holds no session id has none of another agent's: its save says that no id was saved
    let other_named = !id.is_empty() && !resumes && read.is_some_and(|pid| others_session(f, &pid));
    let cfg = session_cfg(&id, f[Field::CfgUnseen.i()], f[Field::Cfg.i()]).map(String::from);
    let claude_session = session_runs(f[Field::Cmd.i()], f[Field::State.i()], agent, wrapped, &id).then_some(id);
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
        other_named,
        apart,
        cfg,
        // cockpit's own are left out: a restore could not tell them from the claude's (#3112)
        role: if f[Field::RoleBy.i()] == "2" { String::new() } else { role_of(f) },
        role_agent: f[Field::RoleBy.i()] == "1",
        desc: if f[Field::DescAuto.i()].is_empty() {
            f[Field::Desc.i()].into()
        } else {
            String::new()
        },
        numbers: numbers::Numbers::parse(f[Field::Numbers.i()]),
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
pub(crate) fn claude_argv_at(pid: &str) -> Option<Vec<String>> {
    claude_argv_by(|name, max| proc_file(pid, name, max))
}

/// #2969: the pane's claude, as [`tree_claude`] finds it.
#[derive(Debug, PartialEq, Eq)]
enum TreeClaude {
    /// this process: it is in front, or the pane runs no agent beside it. With the names of the
    /// agents beside it, stopped or in the background of its shell (#2975)
    One(String, Vec<String>),
    /// several agents side by side and none in front, as claudes stopped with ^Z behind their
    /// shell. This is the first in the tree's order, a guess that no act may take
    Guess(String),
    /// the pane's agent is not Claude Code, or it runs none
    None,
    /// why it cannot tell: the tree cannot be read, or which of several agents side by side is in
    /// front
    CannotTell(&'static str),
}

/// An agent of a pane: its command's name, and its pid with every one under it.
type TreeAgent = (String, Vec<String>);
/// A pane's processes, each pid with its name, and its agents.
type AgentTree = (Vec<(String, String)>, Vec<TreeAgent>);

/// The tree of the pane whose process is `pane_pid`, and each agent in it that no other one runs,
/// in the tree's order. `Err` when neither /proc nor ps could be read, so the pane's own process
/// has no name.
fn tree_agents(pane_pid: &str, procs_t: &mut Option<Procs>) -> Result<AgentTree, &'static str> {
    let procs = lineage(pane_pid, procs_t);
    let mut agents: Vec<TreeAgent> = vec![];
    for (pid, comm) in procs.iter().filter(|(_, c)| agentish(c)) {
        if !agents.iter().any(|(_, under)| under.contains(pid)) {
            agents.push((comm.clone(), lineage(pid, procs_t).into_iter().map(|(p, _)| p).collect()));
        }
    }
    if agents.is_empty() && procs.first().is_none_or(|(_, c)| c.is_empty()) {
        return Err("its process tree cannot be read");
    }
    Ok((procs, agents))
}

/// #2978: the format of a pane's process for [`behind`], and what it gives for a dead pane that
/// tmux keeps open, which has no process, so it is told from a read that failed.
pub const PANE_PID: &str = "#{?pane_dead,dead,#{pane_pid}}";
pub const DEAD: &str = "dead";

/// #2978: the agents a kill of a pane ends besides the program in front ([`behind`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Behind {
    /// the agent in front, by its name: none for the shell or another program
    pub front: Option<String>,
    /// each other one: its name, and whether it is stopped, as with ^Z, or runs in the background
    pub others: Vec<(String, bool)>,
}

/// #2978: the agents that end with the pane whose process is `pane_pid`, as [`PANE_PID`] gives it, and that are not in front
/// there. One that another agent runs is that one's own and not listed. `shown` says that tmux
/// names the pane by an agent, which tells the front one where /proc cannot. `Err` when the agent
/// list, the tree or the one in front cannot be told.
pub fn behind(pane_pid: &str, shown: bool, procs_t: &mut Option<Procs>) -> Result<Behind, &'static str> {
    if pane_pid == DEAD {
        return Ok(Behind::default());
    }
    agents_read()?;
    agents_named()?;
    let (procs, agents) = tree_agents(pane_pid, procs_t)?;
    if agents.is_empty() {
        return Ok(Behind::default());
    }
    let front = match front_of(pane_pid, &procs, &agents) {
        Err(_) if shown && agents.len() == 1 => Some(0),
        f => f?,
    };
    let named = |name: &str| crate::pick::clean(if agentid::claude_cmd(name) { "claude" } else { name });
    let mut others = vec![];
    for (_, (name, under)) in agents.iter().enumerate().filter(|(i, _)| Some(*i) != front) {
        match std::fs::read_to_string(agents::proc_root().join(&under[0]).join("stat")) {
            Ok(s) => others.push((named(name), agents::stat_field(&s, 0) == Some("T"))),
            Err(e) if agents::proc_ended(&e) => {}
            Err(_) => return Err("the state of an agent in it cannot be read"),
        }
    }
    Ok(Behind {
        front: front.map(|i| named(&agents[i].0)),
        others,
    })
}

/// #3011: the programs that end with the pane whose process is `pane_pid`, as [`PANE_PID`] gives it,
/// and that are no agent and run none ([`behind`] has those): each job of the pane's shell, running
/// or stopped, else the pane's own process. And whether nothing runs there: its program has
/// ended ([`DEAD`]), or it is a shell that [`takes_lines`] and is [`at_prompt`] of the pane's
/// terminal, `tty`. `Err` when the tree cannot be read.
pub fn programs(pane_pid: &str, tty: &str) -> Result<(Vec<String>, bool), &'static str> {
    if pane_pid == DEAD {
        return Ok((vec![], true));
    }
    let mut procs_t = None;
    let (procs, agents) = tree_agents(pane_pid, &mut procs_t)?;
    let Some((pid, own)) = procs.first() else {
        return Err("its process tree cannot be read");
    };
    let shell = is_shell(own);
    let (mut names, mut seen): (Vec<String>, Vec<String>) = (vec![], vec![]);
    for (p, name) in procs[1..].iter().filter(|_| shell) {
        if seen.contains(p) {
            continue;
        }
        let under: Vec<String> = lineage(p, &mut procs_t).into_iter().map(|(p, _)| p).collect();
        if !name.is_empty() && !agents.iter().any(|(_, a)| a.iter().any(|a| under.contains(a))) {
            names.push(crate::pick::clean(name));
        }
        seen.extend(under);
    }
    let idle = shell && takes_lines(pid) && at_prompt(pid, tty).unwrap_or(false);
    if names.is_empty() && agents.is_empty() && !idle {
        names.push(crate::pick::clean(own));
    }
    Ok((names, idle))
}

/// #3011: whether the shell `pid` was started with options alone, so to take command lines and not
/// to run a script or a command. One that runs those has its line mode off too, in a `read` of a
/// single key. That holds for the shell's whole life. False when it cannot be read.
fn takes_lines(pid: &str) -> bool {
    std::fs::read(agents::proc_root().join(pid).join("cmdline")).is_ok_and(|c| {
        let mut words = c.strip_suffix(b"\0").unwrap_or(&c).split(|b| *b == 0);
        words.next().is_some_and(|w| !w.is_empty()) && words.all(|w| matches!(w.first(), Some(b'-' | b'+')))
    })
}

/// #3011: whether the shell `pid` waits at its prompt with no job, `None` when that cannot be read.
/// bash, zsh and fish switch the terminal's line mode off while they edit a command line, and on
/// while one runs, so a loop between two commands is no prompt. A shell that edits no line, as dash,
/// never looks so. A stopped or a background job is a child, by the kernel's own list, which names
/// another user's process too, as sudo's, where /proc hides it (`hidepid=2`). The mode is read last:
/// a program that switches it off itself, as less does, takes longer to start than to end. `tty` must
/// be the shell's own terminal still.
fn at_prompt(pid: &str, tty: &str) -> Option<bool> {
    let root = agents::proc_root();
    let stat = std::fs::read_to_string(root.join(pid).join("stat")).ok()?;
    let own: u64 = agents::stat_field(&stat, 4)?.parse().ok()?;
    let t = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(tty)
        .ok()?;
    if t.metadata().ok()?.rdev() != own {
        return None;
    }
    let alone = proc_children(&root, pid)?.is_empty();
    // SAFETY: termios is plain integers, so all zeroes is a value of it.
    let mut mode: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr writes the terminal's settings into `mode`, and `t` stays open over it.
    let read = unsafe { libc::tcgetattr(t.as_raw_fd(), &mut mode) } == 0;
    read.then_some(alone && mode.c_lflag & libc::ICANON == 0)
}

/// #2169, #2969: the claude of the pane whose process is `pane_pid`: its agent, when that is
/// Claude Code's by name ([`agentid::claude_cmd`]). An agent that another agent of the pane runs
/// is never the pane's, so a codex that runs a claude is no Claude pane, and a wrapper named after
/// no agent is passed over. Of agents side by side in one shell the pane's is the one in front
/// ([`front_of`]), whatever the tree's order: the others are stopped with ^Z.
fn tree_claude(pane_pid: &str, procs_t: &mut Option<Procs>) -> TreeClaude {
    let (procs, agents) = match tree_agents(pane_pid, procs_t) {
        Ok(t) => t,
        Err(why) => return TreeClaude::CannotTell(why),
    };
    let claude = |i: usize| agentid::claude_cmd(&agents[i].0).then(|| agents[i].1[0].clone());
    let one = |i: usize| {
        let name = |c: &str| {
            if agentid::claude_cmd(c) {
                "another claude".into()
            } else {
                c.to_string()
            }
        };
        let beside = agents.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, (c, _))| name(c));
        claude(i).map(|pid| TreeClaude::One(pid, beside.collect()))
    };
    let found = match agents.len() {
        0 => return TreeClaude::None,
        1 => one(0),
        _ => match front_of(pane_pid, &procs, &agents) {
            Ok(Some(i)) => one(i),
            Ok(None) => claude(0).map(TreeClaude::Guess),
            Err(why) => return TreeClaude::CannotTell(why),
        },
    };
    found.unwrap_or(TreeClaude::None)
}

/// #3009: whether a set the hooks wrote while tmux named the pane by `stored` is not of `cmd`, the
/// command in front now: the rule of the plugin's format `@cockpit_lent`, for the readers in Rust.
/// With none stored it is so for a claude in a sandbox (`named`), which an agent the hook knew by
/// name runs, and for no other.
pub fn lent(named: &str, stored: &str, cmd: &str) -> bool {
    stored != cmd && (!stored.is_empty() || agents::sandboxed(named))
}

/// #2976, #3009: whether what a claude's hooks left in the pane of FIELDS row `f` is not of the
/// program in front there. They store the command tmux named the pane by, and it is another's when
/// the one in front is neither that nor a shell, or is no claude and the claude they named is
/// seen behind it.
/// After a claude that quit, only its session is left, which is no other agent's. A dead pane has no program in front,
/// and tmux names it by the first word of the command that started it. For what is shown only.
fn other_in_front(f: &[&str]) -> bool {
    let (cmd, named, stored) = (f[Field::Cmd.i()], f[Field::ClaudePid.i()], f[Field::AgentCmd.i()]);
    let empty = |x: Field| unsentinel(f[x.i()]).is_empty();
    if is_shell(cmd) || f[Field::Pid.i()].is_empty() {
        return false;
    }
    if named.is_empty() && stored.is_empty() {
        return empty(Field::State) && !empty(Field::Sess) && !agentid::claude_cmd(cmd);
    }
    lent(named, stored, cmd) || !agentid::claude_cmd(cmd) && named_front(named) == Err(NotFront::Behind)
}

/// The agents cockpit knows by name, `a|b|c`, which cockpit.tmux reads from the same file. The
/// user's list, `@cockpit_agents`, may name a wrapper of theirs too.
pub(crate) const KNOWN: &str = include_str!("../../scripts/lib/agent-names");

/// #3009: whether `cmd` is one of [`KNOWN`] other than Claude Code.
pub(crate) fn other_agent(cmd: &str) -> bool {
    let b = cmd_base(cmd);
    b != "claude" && KNOWN.trim_end().split('|').any(|k| k == b)
}

/// #2969: why no act takes a [`TreeClaude::Guess`].
const NONE_IN_FRONT: &str = "several agents run in it and none is in front";

/// #2969: how many times [`front_of`] reads the foreground group before it cannot tell.
const FRONT_READS: usize = 3;

/// #2969: which of `agents` is in front in the pane whose process is `pane_pid` and whose tree is
/// `procs`: the one with a process of the terminal's foreground group under it, itself or a
/// program it runs in a group of its own, as an editor. `Ok(None)` when that group holds other
/// processes of the pane alone, as its shell. `Err` when it cannot tell: no /proc, a stat that
/// cannot be read for another cause than the process's end, no process of the pane in the group,
/// or another group in front at each second look.
fn front_of(pane_pid: &str, procs: &[(String, String)], agents: &[TreeAgent]) -> Result<Option<usize>, &'static str> {
    const UNREAD: &str = "what is in front of its terminal cannot be read";
    let root = agents::proc_root();
    let stat = |pid: &str| std::fs::read_to_string(root.join(pid).join("stat"));
    let group = || {
        let s = stat(pane_pid).map_err(|_| UNREAD)?;
        agents::stat_field(&s, 5)
            .filter(|g| agents::all_digits(g))
            .map(String::from)
            .ok_or(UNREAD)
    };
    for _ in 0..FRONT_READS {
        let front = group()?;
        let mut members = vec![];
        for (pid, _) in procs {
            match stat(pid) {
                Ok(s) if agents::stat_field(&s, 2).ok_or(UNREAD)? == front => members.push(pid),
                Ok(_) => {}
                Err(e) if agents::proc_ended(&e) => {}
                Err(_) => return Err(UNREAD),
            }
        }
        if group()? != front {
            continue;
        }
        if members.is_empty() {
            return Err("what is in front of its terminal is not in its process tree");
        }
        return Ok(agents.iter().position(|(_, under)| members.iter().any(|m| under.contains(m))));
    }
    Err("what is in front of its terminal changed while cockpit read it")
}

/// #2975: `Err` with why no restart may end the claude in front in the pane whose process is
/// `pane_pid`: another agent runs in the same shell, stopped or in the background, which
/// `respawn-pane -k` ends with it, and nothing says what it holds. An agent that the claude runs
/// itself is its own. When the tree holds no claude by name, as one started by `exec -a claude`,
/// nothing says which claude runs an agent there, so each one refuses. `Err` too when the agent
/// list, the tree or the agent in front cannot be told, as the write that follows cannot be undone.
pub(crate) fn alone(pane: &str, act: Act, pane_pid: &str) -> Result<(), Refused> {
    agents_read().map_err(|why| Refused::no_answer(act, why))?;
    let procs_t = &mut None;
    let beside = match tree_claude(pane_pid, procs_t) {
        TreeClaude::One(_, beside) => beside,
        TreeClaude::None => {
            let agent = lineage(pane_pid, procs_t).into_iter().map(|(_, c)| c).find(|c| agentish(c));
            agent.into_iter().collect()
        }
        TreeClaude::Guess(_) => return Err(Refused::front_unknown(act, pane, NONE_IN_FRONT)),
        TreeClaude::CannotTell(why) => return Err(Refused::front_unknown(act, pane, why)),
    };
    if beside.is_empty() {
        return Ok(());
    }
    let why = format!(
        "its shell also holds {}, stopped or in the background, which a restart would end too: bring it to the front with fg and close it, then try again",
        beside.join(" and ")
    );
    let said = format!("{pane} has a second agent in the background. Type fg, close it, then try again");
    Err(Refused::new(why, said))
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
    /// [`CHILD_SESSION`], and another claude is above it. Or one with another agent cockpit knows
    /// above it ([`other_agent`], #3009), as a `claude -p` that codex runs.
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
/// another claude is above it. It starts at /proc/self, as in a sandbox with the host's /proc this
/// process has another pid there than its own (#3037).
pub(crate) fn launch() -> Launch {
    launch_by("self", |pid, name| proc_bytes(pid, name, CMDLINE_MAX))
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

/// The parent of process `pid` by the /proc files `read` gives, or none at pid 0 or 1.
fn parent_by(pid: &str, read: impl Fn(&str, &str) -> Option<Vec<u8>>) -> Result<Option<String>, String> {
    let stat = read(pid, "stat").ok_or_else(|| format!("cannot read the parent of process {pid}"))?;
    let stat = String::from_utf8_lossy(&stat);
    let p = agents::stat_field(&stat, 1)
        .filter(|p| agents::all_digits(p))
        .ok_or_else(|| format!("cannot read the parent of process {pid}"))?;
    Ok((p != "0" && p != "1").then(|| p.to_string()))
}

/// Each parent of process `me` up to pid 1, 64 at most, or none when one cannot be read (#3070).
fn parents_by(me: &str, read: impl Fn(&str, &str) -> Option<Vec<u8>>) -> Option<Vec<String>> {
    let mut up: Vec<String> = Vec::new();
    while up.len() < 64 {
        let Some(p) = parent_by(up.last().map_or(me, String::as_str), &read).ok()? else {
            break;
        };
        up.push(p);
    }
    Some(up)
}

/// [`launch`] over the /proc files `read` gives, by pid and name. A walk ends with no claude at
/// pid 0 or 1, and is bounded, since a parent chain read across a reused pid could loop. A stat,
/// comm or environment it cannot read on its way is an answer of its own, never "no claude". An
/// environment as long as the cap may be cut, so it counts as unread.
fn launch_by(me: &str, read: impl Fn(&str, &str) -> Option<Vec<u8>>) -> Launch {
    let parent = |pid: &str| parent_by(pid, &read);
    let above = |from: &str, is: fn(&str) -> bool| -> Result<Option<String>, String> {
        let mut pid = from.to_string();
        for _ in 0..64 {
            let Some(p) = parent(&pid)? else {
                return Ok(None);
            };
            let c = read(&p, "comm").ok_or_else(|| format!("cannot read the name of process {p}"))?;
            if is(String::from_utf8_lossy(&c).trim_end_matches('\n')) {
                return Ok(Some(p));
            }
            pid = p;
        }
        Ok(None)
    };
    let walk = || -> Result<Launch, String> {
        let Some(c) = above(me, agentid::claude_cmd)? else {
            return Ok(Launch::NoClaude);
        };
        // #3009: past a process that cannot be read here no agent is seen, as a sudo's under
        // hidepid=2: the claude below it is the pane's all the same
        if matches!(above(&c, other_agent), Ok(Some(_))) {
            return Ok(Launch::Nested);
        }
        let env = read(&c, "environ")
            .filter(|e| (e.len() as u64) < CMDLINE_MAX)
            .ok_or_else(|| format!("cannot read the environment of claude {c}"))?;
        if !env.split(|&b| b == 0).any(|v| v == CHILD_SESSION.as_bytes()) {
            return Ok(Launch::Top);
        }
        Ok(if above(&c, agentid::claude_cmd)?.is_some() {
            Launch::Nested
        } else {
            Launch::Top
        })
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
    /// The pane's name and description ([`ROLE`], [`crate::name::DESC`]), empty when unset (#3064)
    pub name: String,
    pub desc: String,
    /// The project its name is unique in, as [`NamedPane`]'s
    pub project: Option<String>,
    /// No claude runs there by its hooks: they name none, as after a SessionEnd, or one that has ended
    /// ([`agents::claude_ended`]). False while R restarts it (Field::Restarting), as the same session
    /// goes on.
    pub ended: bool,
}

/// Every pane's work dir off the one pane listing ([`pane_listing`]), as `scripts/lib/workdir.sh`
/// gave it to goto. The agent test is the board's ([`row_pane`]), the process tree included, and
/// the rows share one [`Procs`], so it forks at most one `ps` for the list (#2159). Each row's
/// folder is the one rule's ([`pane_dir`]). Cockpit's own panes are left out (#1248). Each
/// carries the session its pane publishes (#1575).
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
    // #3009: the session a claude left to another agent. One only stopped behind it reads its
    // messages when it is back.
    let named = f[Field::ClaudePid.i()];
    let ended =
        f[Field::Restarting.i()].is_empty() && (named.is_empty() || agents::claude_ended(named, f[Field::AgentCmd.i()], f[Field::Pid.i()]));
    let lent = ended && pane.as_ref().is_some_and(|p| p.other);
    let dir = pane
        .and_then(|p| agent_work(p, f, roots))
        .map_or_else(|| plain_work(f[Field::Dir.i()], f[Field::Path.i()]), |(w, _)| w)
        .dir;
    Some(PaneDir {
        id: f[Field::Id.i()].to_string(),
        agent,
        dir,
        session: if lent { String::new() } else { unsentinel(f[Field::Sess.i()]) },
        name: unsentinel(f[Field::Role.i()]),
        desc: unsentinel(f[Field::Desc.i()]),
        project: fleet::project_at(f[Field::Path.i()]),
        ended,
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
    let (dir, name) = (dir.to_string(), crate::branch::semi_esc(folder_of(&w.dir)));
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
/// answer's own id call it (#1769), and lib/workdir.sh asks through `cockpit-tui workdir` (#2467).
/// The info screen tests only that the id is not empty (#2126).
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

/// The agent in `pane` with what it does now and whether it has ended, as the board's fetch reads both, for the
/// question before its kill. The rest as for [`pane_row`].
pub(crate) fn agent_doing(pane: &str) -> Result<Option<Pane>, &'static str> {
    let _pass = ReadPass::begin();
    let Some(f) = pane_fields(pane)? else { return Ok(None) };
    let f: Vec<&str> = f.iter().map(String::as_str).collect();
    Ok(row_pane(&f, &mut None, true).map(|(mut p, _)| {
        work_candidates(&mut p, &f, &transcript::roots(&accounts::listed()));
        p
    }))
}

/// [`one_row`]'s read, which tells a read tmux did not answer, or a row short of FIELDS (#1374),
/// the `Err` [`ROW_UNREAD`], from a pane that is not there or is not an agent's, `Ok(None)`.
fn pane_row(pane: &str) -> Result<Option<(Pane, Vec<String>)>, &'static str> {
    // a pass of its own, or the caller's: the agent test asks for the agent list once for the
    // row, and once for each process of its tree, so an unanswered list would cost a call at
    // each (#2371)
    let _pass = ReadPass::begin();
    // of the callers only `accounts switch` reads `ended`, through `Pane::subs_running` (#1984),
    // and a pane it moves runs claude, so it has not ended
    Ok(pane_fields(pane)?.and_then(|f| {
        let row: Vec<&str> = f.iter().map(String::as_str).collect();
        let (p, _) = row_pane(&row, &mut None, false)?;
        Some((p, f))
    }))
}

/// `pane`'s FIELDS row, `Ok(None)` for a pane that is not there and `Err` as [`pane_row`] has it.
fn pane_fields(pane: &str) -> Result<Option<Vec<String>>, &'static str> {
    let out = tmux(&["display-message", "-p", "-t", pane, FIELDS]).ok_or(ROW_UNREAD)?;
    // A missing pane exits 0 with every field empty: [`pane_answer`] is the test, before the
    // agent test can fork `ps` for a pid that is not there.
    if pane_answer(pane, &out).is_none() {
        return Ok(None);
    }
    let f: Vec<String> = out.trim_end_matches('\n').split(SEP).map(String::from).collect();
    if f.len() < FIELDS_N { Err(ROW_UNREAD) } else { Ok(Some(f)) }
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
/// the status line, which files its reading under the pane's account, and `None` for a
/// pane with a bill (@cockpit_bill, Field::Bill). The outer `None` is no answer from tmux. No run has shown whose allowance the status line
/// reports once the account mod sends the pane's model requests on another account's token, so it
/// files none rather than one under the wrong account.
pub fn note_account_at(pane: &str) -> Option<Option<String>> {
    let (_, f) = one_row(pane)?;
    let f: Vec<&str> = f.iter().map(String::as_str).collect();
    let login = unsentinel(f[Field::Bill.i()]).is_empty();
    Some(login.then(|| account_of(&f, &accounts::listed())).flatten())
}

/// #1604: the pane options the hooks write about the claude a pane runs, which a restart of the
/// pane ends: its state with the text, ask, wait and allowance that go with it and its context
/// fill, the config dir its hooks saw and their mark that they saw none, its session's id,
/// transcript and start folder, its subagent count, its foreground and agent-view marks, the review
/// marks of its Stop, the pull request its status line named ([`pull::PR`]), and the session's name that line wrote (`@cockpit_title`, #2091), which
/// the tile shows in place of the folder's name, and the account mod's bill, its token file, its
/// mark and what it said (#1817), which are [`BILL`], the claude process its SessionStart
/// named (#2290), the mod's draft mark ([`DRAFT`], #2673), and the turn's times
/// with what runs behind it ([`TURN_RECORD`]), which ends with the claude, and auto
/// mode's spent mark ([`SPENT`], #2673). The folder
/// the pane works in, `@cockpit_dir`, `@cockpit_cwd`, `@cockpit_folder` and
/// `@cockpit_dir_before`, is not here: it outlives the claude, and the new one starts in it. Nor are the poller's job binding, which is
/// not about the pane's own claude, and the names and baskets a person or the plugin set.
pub(crate) const CLAUDE_RECORD: [&str; HOOKS_RECORD.len() + TURN_RECORD.len() + 1 + MOD_RECORD.len()] = joined(
    &joined::<{ HOOKS_RECORD.len() + TURN_RECORD.len() + 1 }>(
        &joined::<{ HOOKS_RECORD.len() + TURN_RECORD.len() }>(HOOKS_RECORD, &TURN_RECORD),
        &[SPENT],
    ),
    &MOD_RECORD,
);

/// #2673: the spent mark auto mode leaves on a pane whose restart its draft gate left (`fleet`'s
/// `auto_pane`), as unsent or queued text may be lost, or its hold after a turn that ended in
/// an error (#2838), `<end> <claude>`: the end of the account's closed window as a
/// unix second, and the claude the draft mark was read for, or the one `@cockpit_claude_pid` names.
/// The board shows it only for that claude and before that end (Field::Spent, [`spent_live`]), and
/// only on a claude `m` is offered on (`board::switchable`).
/// Auto mode's next run on the pane unsets it, and so do a move through the account mod and a
/// restart's forget ([`CLAUDE_RECORD`]). A claude that ends, or another that starts, unsets or
/// changes `@cockpit_claude_pid`, which the board compares, so the mark shows nothing then.
pub(crate) const SPENT: &str = "@cockpit_spent";

/// #2673: the spent mark names the pane's own claude, as a tmux format: the board's read of it
/// ([`FIELDS`]) and the draft mark's retry (`panestate::auto_when`) test it.
pub(crate) const SPENT_MINE: &str = spent_mine!();

/// What the hooks and the poller keep of a claude's turns ([`crate::behind`]).
const TURN_RECORD: [&str; 6] = [
    crate::behind::TURN,
    crate::behind::BEHIND,
    crate::behind::MATES,
    crate::behind::QUIET,
    crate::behind::OPENED,
    crate::panestate::REFUSED,
];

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

/// #3043: whether the claude the hooks last named in a pane ran in a sandbox
/// ([`agents::trace`]): `1` yes, `0` no, unset when no hook could tell. A SessionEnd and a sweep
/// leave it, so it still speaks of a claude that ended, whose `o` starts the next one outside. The
/// next claude's start rewrites it (`hook::session::calls`). Nobody asks it of a claude that runs:
/// [`mark_apart`](agents::mark_apart) tells that.
pub(crate) const SANDBOXED: &str = "@cockpit_sandboxed";

/// #3043: why a resume asks first of an ended claude whose [`SANDBOXED`] reads `trace`: only `0`
/// goes with no question. The one test of the board's `o` and `resume command`.
pub(crate) fn ran_apart(trace: &str) -> Option<&'static str> {
    match trace {
        "0" => None,
        "1" => Some("It ran in a sandbox, or in one cockpit cannot rule out"),
        _ => Some("Cockpit cannot tell whether it ran in a sandbox"),
    }
}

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
    /// `0`, and the mark or the hooks name another claude than the one in front
    Other,
}

/// #2673: [`Draft`] of the draft mark `mark` on a pane whose claude in front is `claude`.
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
pub(crate) const BILL: [&str; 5] = ["@cockpit_bill", "@cockpit_bill_file", BILL_MOD, "@cockpit_bill_said", RL_FROM];

/// #3254: `<session id>_<time>_<used 5h>_<reset 5h>_<used 7d>_<reset 7d>`, what the session's last status line showed: the
/// payload's time spent on answers and its limits (hook/statusline.rs). It starts with [`RL_OWN`] once an answer came on the
/// pane's login since its bill last changed, and moves to a new answer only after the account's file has it, so a line whose
/// run was cut off is filed by the next one. Each write that changes the bill unsets it, but for the SessionStart of a new
/// session in a pane with no bill, which writes [`unanswered`].
pub(crate) const RL_FROM: &str = "@cockpit_rl_from";
/// What [`RL_FROM`] starts with once an answer came on the login: every later one is on it too until the bill
/// changes, also in the session that `/clear` starts.
pub(crate) const RL_OWN: &str = "own_";

/// [`RL_FROM`] of the new session `sid`, which has no answer yet: its first one is a new one ([`newer`]).
pub(crate) fn unanswered(sid: &str) -> String {
    format!("{sid}_0_-_-_-_-")
}

/// Whether the payload's mark `line` shows an answer that `mark`, the pane's with no [`RL_OWN`], does not: the one rule of a
/// new reading. The payload repeats the last answer's limits, so the time has grown, or a window has another share or reset
/// under the same time, as a refused request may take none. Both only in one session: `/clear` starts the time at 0 again, and
/// a resumed conversation may bring old limits.
fn newer(mark: &str, line: &str) -> bool {
    let parts = |m: &str| {
        let (sid, rest) = m.split_once('_')?;
        let (time, limits) = rest.split_once('_')?;
        Some((
            sid.to_string(),
            time.parse::<u64>().ok()?,
            reading_fields(&format!("0_{limits}"))?.1,
        ))
    };
    let Some((then, now)) = parts(mark).zip(parts(line)) else {
        return false;
    };
    let moved = || then.2.into_iter().zip(now.2).any(|(a, b)| a.zip(b).is_some_and(|(a, b)| a != b));
    then.0 == now.0 && (now.1 > then.1 || now.1 == then.1 && moved())
}

/// #2331, #2646: the account mod's mark, one of [`BILL`]: `loaded <pid>:<start>`
/// ([`loaded_claude`]) or `held`. A SessionStart keeps a loaded mark that names the claude it
/// starts (`hook::session::calls`).
pub(crate) const BILL_MOD: &str = "@cockpit_bill_mod";

/// #2290, #2646: the claude a loaded mark names, the `<pid>:<start>` after `loaded `, or `None` for
/// any other mark. The one reader of that shape, for the switch and a SessionStart.
pub(crate) fn loaded_claude(mark: &str) -> Option<&str> {
    mark.strip_prefix("loaded ")
}

/// [`CLAUDE_RECORD`] but [`TURN_RECORD`] and [`MOD_RECORD`].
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
    pull::PR,
    "@cockpit_claude_pid",
    "@cockpit_agent_cmd",
    SANDBOXED,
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

/// #2673: one tmux call that runs `args` on `pane` only while its [`DRAFT`] reads `0` for `claude`,
/// the one the caller read as in front (#2983), its `@cockpit_claude_pid` names that one, and its `@panestate` reads `state`, all read in the
/// same call. With `state` `None`, for a hand restart without a yes to the
/// background, the turn is over: `done` or `error`. Auto mode passes `done` (#2838). A hand restart with a yes to the background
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
/// unset or `1` mark does. A `claude` that is not `<pid>:<start>` in digits ([`agents::split_key`])
/// never passes, and never goes into the format. This test is the one
/// place that decides whether a pane with no mark restarts (#2673: the owner's call). Its other
/// branch prints [`LEFT`], which the caller reads in tmux's answer. `args` stand as tmux would
/// read them as its own arguments: a lone `;` ends a command, and one that ends in `\;`
/// ([`crate::branch::semi_esc`]) holds a `;` there. In the branch, which tmux parses as one
/// command string and expands no format in, a `;` stays bare and every other argument goes in
/// single quotes, each `'` in it as `'\''`. A key pressed after this call's test and before its
/// respawn is not seen: the mark's write is one call of the mod's after the key.
pub(crate) fn when_no_draft(pane: &str, args: &[String], claude: &str, state: Option<&str>) -> Option<Vec<String>> {
    let mine = match agents::split_key(claude) {
        Some(_) => format!("#{{&&:#{{==:#{{@cockpit_claude_pid}},{claude}}},#{{==:#{{{DRAFT}}},0 {claude}}}}}"),
        None => "0".to_string(),
    };
    let over = match state {
        None => crate::panestate::TURN_OVER.to_string(),
        Some(s) if State::from(s).as_str() == s => format!("#{{==:#{{@panestate}},{s}}}"),
        Some(_) => return None,
    };
    let test = format!("#{{?#{{&&:{mine},{over}}},1,0}}");
    // -l prints the word as it is, never read as a format
    let left = format!("display-message -p -l {LEFT}");
    Some(
        [
            "if-shell",
            "-F",
            "-t",
            pane,
            test.as_str(),
            branch_body(args).as_str(),
            left.as_str(),
        ]
        .map(String::from)
        .to_vec(),
    )
}

/// `args`, tmux's own arguments, as the one command string an if-shell's branch is, by
/// [`when_no_draft`]'s rule for them.
pub(crate) fn branch_body(args: &[String]) -> String {
    let word = |a: &String| {
        if a == ";" {
            return a.clone();
        }
        let a = a.strip_suffix("\\;").map_or_else(|| a.clone(), |s| format!("{s};"));
        format!("'{}'", a.replace('\'', "'\\''"))
    };
    args.iter().map(word).collect::<Vec<_>>().join(" ")
}

/// #2673: what the other branch of [`when_no_draft`], and of a bill written again (#2868), prints: its test did not hold.
pub(crate) const LEFT: &str = "cockpit-draft-left";

/// `accounts switch`'s read of one pane (#1725): its agent off [`one_row`], with the subagents
/// the fetch fills ([`fill_subs`], #1984) under `listed`'s transcript roots, a running turn Esc
/// cut read as the fetch reads it ([`esc_cut`], #2671), and the account
/// [`account_of`] names for it in `listed`, then its login account ([`login_of`], #1817). `Ok(None)` for
/// a pane that is not there or not an agent's, and `Err` as [`pane_row`] has it. Known gap, `esc_cut`'s own: between Enter and
/// Claude Code writing the prompt row, a claude that has started a new turn after an interrupt
/// still reads as no state, so a yes given in that gap lets the last look pass and the restart cut
/// the new prompt off. The gap lasts until Claude Code writes the row.
pub(crate) fn agent_at(pane: &str, listed: &[(String, std::path::PathBuf)]) -> Result<Option<AgentAt>, &'static str> {
    Ok(agent_row(pane, listed)?.map(|(p, f)| {
        let f: Vec<&str> = f.iter().map(String::as_str).collect();
        (p, account_of(&f, listed), login_of(&f, listed))
    }))
}

/// An agent, its account and its login account, as [`agent_at`] reads them.
type AgentAt = (Pane, Option<String>, Option<String>);

/// [`agent_at`]'s agent and the FIELDS row it was read off ([`pane_row`]): its subagents filled
/// under `listed`'s transcript roots ([`fill_subs`]), and a running turn Esc cut read as no state
/// ([`esc_cut`]).
fn agent_row(pane: &str, listed: &[(String, std::path::PathBuf)]) -> Result<Option<(Pane, Vec<String>)>, &'static str> {
    let Some((mut p, row)) = pane_row(pane)? else { return Ok(None) };
    let f: Vec<&str> = row.iter().map(String::as_str).collect();
    let roots = transcript::roots(listed);
    fill_subs(&mut p, &f, &roots, true);
    let (sess, path) = (p.sess.clone(), p.path.clone());
    esc_cut(&mut p, || {
        transcript::locate(&roots, f[Field::Transcript.i()], &sess, &path).is_some_and(|t| read_facts(&t.to_string_lossy()).interrupted)
    });
    Ok(Some((p, row)))
}

/// #2671: what `cockpit-tui resume restart` and `accounts switch` (#2902) read of a pane, all off one read of its FIELDS row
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
    /// its login account, as [`agent_at`] gives it ([`login_of`])
    pub(crate) login: Option<String>,
}

/// #2671: [`Restarting`] for pane `pane`, with `listed` the accounts, as [`agent_at`] takes
/// them, with its `Ok(None)` and its `Err`.
pub(crate) fn restart_read(pane: &str, listed: &[(String, std::path::PathBuf)]) -> Result<Option<Restarting>, &'static str> {
    Ok(agent_row(pane, listed)?.map(|(p, row)| {
        let f: Vec<&str> = row.iter().map(String::as_str).collect();
        Restarting {
            layout: layout_pane(&f, &mut None),
            bill: unsentinel(f[Field::Bill.i()]),
            on: account_of(&f, listed),
            login: login_of(&f, listed),
            pane: p,
        }
    }))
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
    /// #2975: no other agent ran in its shell ([`alone`]), for a write that ends the shell.
    Alone,
}

/// #2696: the claude `p` runs, for [`Seen::Claude`], as `<pid>/<session>/<claude>`: the pane's
/// process and its session id ([`claude_id_of`]), then the claude its hooks named. A restart
/// (`respawn-pane -k`) gives the pane a new process. A claude quit and resumed in the same shell
/// keeps the first two, and the third tells it apart (#2986). It is empty where no hook named one.
pub(crate) fn claude_id(p: &Pane) -> String {
    format!("{}/{}", claude_id_of(&p.pid, &p.sess), p.claude)
}

/// #2986: whether [`claude_id`]s `a` and `b` name one claude process in two sessions, as after
/// `/clear` or `/resume`.
fn session_moved(a: &str, b: &str) -> bool {
    let cut = |id: &str| {
        let (pid, rest) = id.split_once('/')?;
        let (_, claude) = rest.split_once('/')?;
        (!claude.is_empty()).then(|| (pid.to_string(), claude.to_string()))
    };
    cut(a).is_some() && cut(a) == cut(b)
}

/// #2875: pane process `pid` and session `sess`, as one read of the pane gives them without a whole
/// row: the start of [`claude_id`], and with the claude's name the panel's id of it.
pub(crate) fn claude_id_of(pid: &str, sess: &str) -> String {
    format!("{pid}/{sess}")
}

/// #3009: `Ok` when the claude `named`, a pane's `@cockpit_claude_pid`, still runs and is in front
/// there ([`in_front`]): the one test before an act on the claude of a pane. A launcher that started it
/// is in its process group, so it is no other program (#2984). `Err` with why not.
pub(crate) fn named_front(named: &str) -> Result<(), NotFront> {
    let Some((pid, _)) = agents::split_key(named) else {
        return Err(NotFront::Unnamed);
    };
    if !agents::alive(named) {
        return Err(NotFront::Ended);
    }
    match in_front(pid) {
        Some(true) => Ok(()),
        Some(false) => Err(NotFront::Behind),
        None => Err(NotFront::Unread),
    }
}

/// #3009: why the claude a pane's hooks named is not in front there ([`named_front`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotFront {
    /// no hook named one
    Unnamed,
    Ended,
    /// it runs in its pane, but not in front
    Behind,
    /// what is in front cannot be read
    Unread,
}

impl NotFront {
    /// The refusal to `act` on `pane` for it.
    pub(crate) fn refused(self, act: Act, pane: &str) -> Refused {
        let unknown = || format!("{pane} wasn't restarted, cockpit doesn't know it yet. Send it a prompt first");
        match self {
            NotFront::Unnamed => Refused::new(
                "no hook named its claude to cockpit: send it a prompt first, or close it and start it again by hand",
                unknown(),
            ),
            NotFront::Ended => Refused::new(
                "the claude its hooks last named has ended: send the one in front a prompt first",
                unknown(),
            ),
            NotFront::Behind => Refused::new(
                "another program is in front of its claude: close it or bring the claude back with fg, or send it a prompt if it is a claude",
                format!("another program is open in {pane}. Close it, or type fg, then try again"),
            ),
            NotFront::Unread => Refused::front_unknown(
                act,
                pane,
                "what is in front of its claude cannot be read: close the claude and start it again by hand",
            ),
        }
    }
}

/// #3009: `got`, a read of `pane` whose agent `p` takes out, when a claude is in front there, else
/// why not. A live one that the hooks named is told from none: behind an editor it opened, or in front
/// but started by a program that tmux names the pane by, as a script or docker. A read tmux did not
/// answer says nothing of the pane.
pub(crate) fn claude_of_read<T>(pane: &str, act: Act, got: Result<Option<T>, &'static str>, p: impl Fn(&T) -> &Pane) -> Result<T, Refused> {
    match got.map_err(|why| Refused::no_answer(act, format!("{pane}: {why}")))? {
        Some(g) if agentid::is_claude(&p(&g).cmd, true) => Ok(g),
        Some(g) if agents::alive(&p(&g).claude) || agents::sandboxed(&p(&g).claude) => {
            let p = p(&g);
            let why = if agents::sandboxed(&p.claude) {
                lent(&p.claude, &p.claude_cmd, &p.cmd).then_some(NotFront::Behind)
            } else {
                named_front(&p.claude).err()
            };
            Err(match why {
                Some(no) => no.refused(act, pane).because(|why| format!("{pane}: {why}")),
                None => {
                    let why = format!(
                        "{pane}: {} runs its claude, and cockpit cannot start it again that way: close the claude and start it again by hand",
                        crate::pick::clean(&p.cmd)
                    );
                    Refused::start_unknown(act, pane, why)
                }
            })
        }
        _ => Err(Refused::gone(pane, format!("{pane} is gone or runs no claude"))),
    }
}

/// #2875: whether claude process `pid` is in front of its terminal: its process group is the
/// terminal's foreground group, read off its stat as [`fg_job`] reads a pane's. Not so for a
/// claude stopped with ^Z or put in the background with a shell in front, nor for one that opened
/// a program of its own there, as an editor: text pasted then would go to that program.
/// `None` when its stat cannot be read, and for a claude with no terminal of its own, as under
/// setsid or `bwrap --new-session`, whose foreground group reads -1 (#3009).
pub(crate) fn in_front(pid: &str) -> Option<bool> {
    let stat = std::fs::read_to_string(agents::proc_root().join(pid).join("stat")).ok()?;
    let front = agents::stat_field(&stat, 5).filter(|g| *g != "-1")?;
    Some(agents::stat_field(&stat, 2)? == front)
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
    pub(crate) fn words(self) -> (&'static str, &'static str) {
        match self {
            Act::Switch => ("the switch", "its account was not switched"),
            Act::Restart => ("the restart", "it was not restarted"),
        }
    }

    /// What did not happen, as a sentence for the person starts.
    pub(crate) fn not(self) -> &'static str {
        match self {
            Act::Switch => "account not changed",
            Act::Restart => "not restarted",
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
/// #2671: `act` names who read it first, and what it did not do, in each refusal. #2969: another
/// claude stopped with ^Z in the same shell may have written the session and the state the pane
/// holds, so both go only when the claude the hooks named is the one in front ([`named_front`], #3009).
pub(crate) fn unchanged(pane: &str, act: Act, seen: &[Seen]) -> Result<(), Refused> {
    let (reader, undone) = act.words();
    let found = accounts::read().map_err(|why| Refused::accounts_unread(act, why))?;
    let (p, on, _) = claude_of_read(pane, act, agent_at(pane, &found.accounts), |g| &g.0)
        .map_err(|no| no.because(|why| format!("{why}; {undone}: nothing changed")))?;
    // a move of one in a sandbox through the account mod restarts nothing, so it goes
    if act == Act::Restart || !agents::sandboxed(&p.claude) {
        named_front(&p.claude).map_err(|no| {
            no.refused(act, pane)
                .because(|why| format!("{pane}: {why}; {undone}: nothing changed"))
        })?;
    }
    let unread = subagents::take_unread();
    for s in seen {
        match s {
            Seen::Idle { by, free } => {
                if let Some(why) = &unread {
                    let why = format!("{pane}'s background subagents cannot be read now ({why}), so {undone}: nothing changed");
                    return Err(Refused::maybe_busy(pane, why));
                }
                let why = |now: &str| format!("{pane} started working ({now}) after {reader} read it, so {undone}: nothing changed");
                match p.busy(*by) {
                    Verdict::Busy(busy) => return Err(Refused::works_again(pane, why(&busy.now(p.state)))),
                    Verdict::Ask(doubt) if *free => return Err(Refused::changed(pane, why(doubt.now()))),
                    _ => {}
                }
            }
            Seen::Claude(id) => {
                let now = claude_id(&p);
                if now != *id {
                    let why = if session_moved(&now, id) {
                        format!(
                            "{pane} is in another session than when it was read, as after /clear or /resume, so {undone}: nothing changed, try again"
                        )
                    } else {
                        format!("{pane} runs another claude than when it was read: nothing changed")
                    };
                    return Err(Refused::changed(pane, why));
                }
            }
            Seen::Account(a) if on != *a => {
                let now = on.as_deref().unwrap_or("no account");
                let was = a.as_deref().unwrap_or("no account");
                let why = format!("{pane} is on {now}, not {was} as when {reader} read it: nothing changed");
                return Err(Refused::changed(pane, found.with_pool_note(why)));
            }
            Seen::Pressed(a) if on.as_deref() != Some(a.as_str()) => {
                let now = on.as_deref().unwrap_or("no account");
                let why = format!("{pane} is on {now}, not {a} as when you pressed it: nothing changed");
                return Err(Refused::changed(pane, found.with_pool_note(why)));
            }
            Seen::Alone => {
                alone(pane, act, &p.pid).map_err(|no| no.because(|why| format!("{pane}: {why}: nothing changed")))?;
            }
            Seen::Account(_) | Seen::Pressed(_) => {}
        }
    }
    Ok(())
}

/// The panes whose agent runs, not ended, by the board's own read and agent test ([`row_pane`]), each with the account that
/// `of` gives its FIELDS row, off the one pane listing ([`pane_listing`]). It looks up no session and reads no
/// transcript, so it never waits for a `claude agents`. A claude started outside tmux is no such pane. `Err` when the
/// board cannot name panes: tmux gives no list, or cut it at each read ([`listing_why`], #2718), or the agent list is
/// unread ([`agents_read`]) or empty ([`agents_named`], #2056).
fn agents_with(of: impl Fn(&[&str]) -> Option<String>) -> Result<Vec<Pane>, String> {
    let rows = pane_listing("account panes", FIELDS, SEP).map_err(|e| match e {
        Reread::Tmux(e) => format!("tmux gave no list of panes: {e}"),
        e => listing_why(e),
    })?;
    agents_read()?;
    agents_named()?;
    let (mut procs_t, mut skipped) = (None, 0);
    let on = rows
        .iter()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(SEP).collect();
            // #2544: a whole row whose pane or window id breaks its rule names no pane: dropped and counted
            if f.len() >= FIELDS_N && !row_ids_ok(&f) {
                skipped += 1;
                return None;
            }
            let (mut p, _) = row_pane(&f, &mut procs_t, true)?;
            p.account = of(&f);
            (!p.ended).then_some(p)
        })
        .collect();
    skipped_rows("accounts list-panes", skipped);
    Ok(on)
}

/// An account of a list of them, off a FIELDS row.
type AccountOf = fn(&[&str], &[(String, std::path::PathBuf)]) -> Option<String>;

/// [`agents_with`] the account of `listed` that pays for each ([`account_of`]).
pub(crate) fn agents_paid(listed: &[(String, std::path::PathBuf)]) -> Result<Vec<Pane>, String> {
    agents_with(|f| account_of(f, listed))
}

/// The panes that account `name` pays for ([`agents_paid`]). One whose hooks have not run or saw no dir is none of them.
/// `Err` also when the accounts cannot be read ([`accounts::read`]), or `name` is not among them.
pub(crate) fn agents_on(name: &str) -> Result<Vec<String>, String> {
    agents_of(name, account_of)
}

/// #1815: the panes whose claude uses the folder of account `name` ([`uses`]), whoever pays, for a write to that folder, as
/// Claude Code writes there too. One that started where another ended counts for that one's folder until its own hook says
/// where it is. `Err` as [`agents_on`] has it.
pub(crate) fn agents_in(name: &str) -> Result<Vec<String>, String> {
    agents_of(name, uses)
}

/// The panes that `of` names account `name` for, off their FIELDS rows.
fn agents_of(name: &str, of: AccountOf) -> Result<Vec<String>, String> {
    let found = accounts::read()?;
    if !found.accounts.iter().any(|(n, _)| n == name) {
        return Err(found.with_pool_note(format!(
            "account {name} is not listed (\"$TMUX_COCKPIT_DIR\"/bin/cockpit-tui accounts says why), so no pane is named for it"
        )));
    }
    let on = agents_with(|f| of(f, &found.accounts))?.into_iter();
    Ok(on.filter(|p| p.account.as_deref() == Some(name)).map(|p| p.id).collect())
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
/// carries its name, any other pane is named by its window (#2116), or by its program when the window
/// is named after another pane (Field::Beside). `read` is [`agents_read`]'s answer, and [`NoLabel::ListUnread`] stands for a label while the list is unread, as the window
/// would stand in for an agent's name. The one rule of [`label_of`] and of [`pane_dirs`]' labels,
/// which a start note's mail prints (#2683).
fn row_label(f: &[&str], pane: Option<&Pane>, read: Result<(), &str>) -> Result<Label, NoLabel> {
    read.map_err(|_| NoLabel::ListUnread)?;
    Ok(match pane {
        Some(p) => p.full_label(),
        None => Pane {
            wher: f[Field::Wher.i()].into(),
            name: f[if f[Field::Beside.i()].is_empty() { Field::Name } else { Field::Cmd }.i()].into(),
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

/// #284: the screen on the board, `n` rows of `w` cells of the selected agent's visible
/// screen, as [`view`] picks them. One fork: the capture, then the cursor, in
/// one tmux command, so the two describe the same moment. `None` when it fails. A pane wider
/// than `w` has the lines that its program broke in one piece first ([`whole_lines`]).
/// `asked`: the questions that the board shows itself, whose dialog is left out ([`crate::panel::last::without_question`]).
pub fn screen(id: &str, n: usize, w: usize, asked: &[String]) -> Option<String> {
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
        "#{cursor_flag} #{cursor_y} #{pane_width}",
    ])?;
    let out = strip_osc(&out);
    let (body, cursor, pane) = split_cursor(&out)?;
    // the board has a box of its own under it (#3281)
    let body = crate::panel::last::without_empty_box(body);
    let body = crate::panel::last::without_question(body, asked);
    let cursor = cursor.filter(|y| *y < body.split('\n').count());
    let (body, cursor) = match pane > w {
        true => whole_lines(body, cursor, pane),
        false => (body.to_string(), cursor),
    };
    let v = view(&body, cursor, n, w);
    // the rows the cap took come back blank, so the newest stays where it was
    let kept = cap(&v);
    let lost = v.matches('\n').count() - kept.matches('\n').count();
    Some("\n".repeat(lost) + &kept)
}

/// The answers that the window of `plan` in pane `id` has now ([`crate::ask::model::offered`]). `None` when tmux did not say.
pub fn plan_answers(id: &str, plan: &str) -> Option<Vec<crate::ask::model::Choice>> {
    tmux(&["capture-pane", "-p", "-t", id]).map(|s| crate::ask::model::offered(plan, &s))
}

/// A capture's rows, its cursor row, `None` when the cursor is hidden, and the pane's width, off
/// the `#{cursor_flag} #{cursor_y} #{pane_width}` line that ends it. `None` without that line.
pub fn split_cursor(out: &str) -> Option<(&str, Option<usize>, usize)> {
    let out = out.strip_suffix('\n').unwrap_or(out);
    let (body, tail) = out.rsplit_once('\n').unwrap_or(("", out));
    let (flag, rest) = tail.split_once(' ')?;
    let (y, width) = rest.split_once(' ')?;
    let (y, width): (usize, usize) = (y.parse().ok()?, width.parse().ok()?);
    match flag {
        "1" => Some((body, Some(y), width)),
        "0" => Some((body, None, width)),
        _ => None,
    }
}

/// The rows of a pane `pane` cells wide, each text that its program broke at a blank in one line again, and the line its
/// cursor's row is in. Claude Code breaks its own text, so tmux knows of no long line there (`-J` joins none), and a
/// narrower board would break each row a second time. A row goes on in the next one when that one's first word did not
/// fit behind it and stands where the text above starts, with no sign of a list. An empty row, a frame or a table ends
/// the text, and so does the cursor's row, which stays a line of its own. So does a break that can be inside a word: in a
/// row that is one word or as wide as the pane, beside a character of two cells, as in Chinese, and between two words
/// that are together too long for a row, as the parts of an address are.
fn whole_lines(screen: &str, cursor: Option<usize>, pane: usize) -> (String, Option<usize>) {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    let indent = |t: &str| t.len() - t.trim_start().len();
    let (mut out, mut at): (Vec<String>, Option<usize>) = (vec![], None);
    // the row above without the blanks at its end, and the cell its text started at
    let (mut above, mut col) = (String::new(), 0);
    for (y, raw) in screen.split('\n').enumerate() {
        let row = plain_row(raw);
        let row = row.trim_end();
        let word = row.split_whitespace().next().unwrap_or("");
        let before = above.split_whitespace().last().unwrap_or("");
        let wide = |c: Option<char>| c.is_some_and(|c| c.width() == Some(2));
        let goes_on = !word.is_empty()
            && ![above.as_str(), row].iter().any(|t| t.contains(is_frame))
            && indent(row) == col
            && item(row, false) == indent(row)
            && above.get(item(&above, false)..).is_some_and(|t| t.contains(' '))
            && above.width() < pane
            && above.width() + 1 + word.width() > pane
            && col + before.width() + word.width() <= pane
            && !wide(before.chars().last())
            && !wide(word.chars().next())
            && cursor.is_none_or(|c| c != y && c + 1 != y);
        match out.last_mut().filter(|_| goes_on) {
            Some(line) => *line = format!("{} {}", bare(line, false), bare(raw, true)),
            None => {
                out.push(raw.to_string());
                col = row[..item(row, false)].width();
            }
        }
        if cursor == Some(y) {
            at = Some(out.len() - 1);
        }
        above = row.to_string();
    }
    (out.join("\n"), at)
}

/// A captured row without the blanks at its start or, without `start`, at its end. Every escape stays, as the colours
/// of the text behind it hang on them.
fn bare(raw: &str, start: bool) -> String {
    let (mut parts, mut rest) = (vec![], raw);
    while let Some(c) = rest.chars().next() {
        let (part, tail) = rest.split_at(if c == '\x1b' { escape(rest) } else { c.len_utf8() });
        parts.push(part);
        rest = tail;
    }
    let blank = |p: &&str| matches!(*p, " " | "\t");
    let text = |p: &&str| !blank(p) && !p.starts_with('\x1b');
    let (from, to) = match start {
        true => (0, parts.iter().position(text).unwrap_or(parts.len())),
        false => (parts.iter().rposition(text).map_or(0, |i| i + 1), parts.len()),
    };
    let keep = |(i, p): (usize, &&str)| (!(from..to).contains(&i) || !blank(p)).then(|| p.to_string());
    parts.iter().enumerate().filter_map(keep).collect()
}

/// The part of a visible `screen` that fills `rows` rows of `w` cells, a long line wrapped ([`wrap_row`]). Its used
/// part runs to the cursor's row or the last row with text, whichever is lower; rows past it
/// are never content. A used part that fits is all of it from row 0, as the pane
/// looks. A taller one:
/// - with the cursor shown (Claude Code, vim, a shell): the cursor sits a third down, as in tmux's
///   choose-tree preview (screen-write.c, `screen_write_preview`), or lower when the used part ends before
///   the rows do.
/// - with the cursor hidden (htop): the view ends at the last row
///   with text.
///
/// It is counted in the rows that are drawn, so it can start and end inside a long line. The first line is whole, and
/// the reader keeps the last `rows` rows. The last one is cut.
pub fn view(screen: &str, cursor: Option<usize>, rows: usize, w: usize) -> String {
    let mut lines: Vec<&str> = screen.split('\n').collect();
    let text = lines.iter().rposition(|l| !plain_row(l).trim().is_empty());
    let Some(end) = text.max(cursor) else {
        return String::new();
    };
    lines.resize(end + 1, "");
    let wrapped: Vec<_> = lines.iter().map(|l| wrap_row(&plain_row(l), w)).collect();
    let over = |n: usize| wrapped[..n].iter().map(Vec::len).sum::<usize>();
    let last = over(lines.len()).saturating_sub(rows);
    let top = cursor.map_or(last, |c| over(c).saturating_sub(rows / 3).min(last));
    // the line that holds the drawn row `at`, and which of its rows that is
    let line = |at: usize| {
        let n = (0..end).find(|n| over(n + 1) > at).unwrap_or(end);
        (n, at - over(n))
    };
    let (from, _) = line(top);
    let (to, row) = line((top + rows).min(over(lines.len())) - 1);
    if let Some((shown, _)) = wrapped[to].get(row).filter(|_| row + 1 < wrapped[to].len()) {
        lines[to] = head(lines[to], shown.end);
    }
    lines[from..=to].join("\n")
}

/// The captured row `raw` up to the byte `to` of its text ([`plain_row`]).
fn head(raw: &str, to: usize) -> &str {
    let mut at = 0;
    while let Some(c) = raw[at..].chars().next() {
        let next = at + if c == '\x1b' { escape(&raw[at..]) } else { c.len_utf8() };
        if plain_row(&raw[..next]).len() > to {
            break;
        }
        at = next;
    }
    &raw[..at]
}

/// `text` from the cell `col` on as the terminal lays it out: a tab pads to the next stop of 8, and a
/// grapheme holding any other control takes no cell, as ratatui drops it.
pub fn lay_text(text: &str, col: &mut usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let mut out = String::new();
    for g in text.graphemes(true) {
        if g == "\t" {
            let n = 8 - *col % 8;
            out.extend(std::iter::repeat_n(' ', n));
            *col += n;
        } else if !g.contains(char::is_control) {
            out.push_str(g);
            *col += g.width();
        }
    }
    out
}

/// The text of a captured row as it is drawn, without its colours.
fn plain_row(l: &str) -> String {
    let (mut out, mut rest) = (String::new(), l);
    while let Some(k) = rest.find('\x1b') {
        out.push_str(&rest[..k]);
        rest = &rest[k + escape(&rest[k..])..];
    }
    lay_text(&(out + rest), &mut 0)
}

/// The bytes of the escape `s` starts with. A CSI runs to its final byte, 0x40..=0x7e; any other escape is two bytes.
fn escape(s: &str) -> usize {
    let esc = &s[1..];
    1 + match esc.strip_prefix('[') {
        Some(csi) => 1 + csi.find(|c: char| ('\x40'..='\x7e').contains(&c)).map_or(csi.len(), |e| e + 1),
        None => esc.chars().next().map_or(0, char::len_utf8),
    }
}

/// A character of a frame or a table.
fn is_frame(c: char) -> bool {
    ('\u{2500}'..='\u{257f}').contains(&c)
}

/// The byte at which the text of a list's item starts, `  1. ` and `❯ `: leading blanks, then marks and numbers that end
/// in a blank. With `plain` a number without a dot is one too, as in a diff.
fn item(text: &str, plain: bool) -> usize {
    let end = text.trim_end().len();
    let mut item = end - text[..end].trim_start().len();
    while let Some((mark, _)) = text[item..end].split_once(' ')
        && let number = mark.trim_end_matches('.')
        && !mark.is_empty()
        && (number.chars().all(|c| c.is_ascii_digit()) && (plain || number != mark) || mark.chars().all(|c| !c.is_alphanumeric()))
    {
        item += mark.len();
        item += text[item..end].len() - text[item..end].trim_start().len();
    }
    item
}

/// How a screen's row `text` goes over rows of `w` cells: the bytes each one shows, and the blanks before them, which put
/// it under the text of a list's item. It breaks at a blank where it can. Blanks and frame lines at the end of a row are
/// as wide as the pane they come from, so they never make a row of their own: where the rest fits, it is one row.
/// A border, from a frame line to a frame line, is always one row, also with a title in it.
pub fn wrap_row(text: &str, w: usize) -> Vec<(std::ops::Range<usize>, usize)> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let cells = |t: &str| t.graphemes(true).map(|g| g.width()).sum::<usize>();
    // a table's row starts and ends in one of these, and holds text
    let border = |c: char| is_frame(c) && !"\u{2502}\u{2503}\u{2551}".contains(c);
    let end = text.trim_end_matches(|c: char| c == ' ' || is_frame(c)).len();
    if w == 0 || text.trim().starts_with(border) && text.trim().ends_with(border) || cells(&text[..end]) <= w {
        return vec![(0..text.len(), 0)];
    }
    let item = item(&text[..end], true);
    let pad = Some(cells(&text[..item])).filter(|n| *n <= w / 3).unwrap_or(0);
    let (mut out, mut from, mut left) = (vec![], 0, 0);
    while from < end {
        let (mut used, mut to, mut blank) = (left, from, None);
        for (i, g) in text[from..end].grapheme_indices(true) {
            if used + g.width() > w && to > from {
                break;
            }
            used += g.width();
            to = from + i + g.len();
            if g == " " && from + i > item {
                blank = Some(to);
            }
        }
        if to < end && !text[to..].starts_with(' ') {
            to = blank.unwrap_or(to);
        }
        out.push((from..to, left));
        from = end - text[to..end].trim_start_matches(' ').len();
        left = pad;
    }
    out
}

/// `s` with every OSC sequence (`ESC ]` up to a BEL or `ESC \`) taken out. One
/// with no end ends at its line's end, so it never eats the next line.
pub(crate) fn strip_osc(s: &str) -> String {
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

/// How long is left, in at most five columns: 32s, 7m12s, 1h04m, 3d. How long ago is [`fmt_age`]. Seconds drop past ten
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

/// How long ago something was, on every screen, in its one biggest unit: `22s`, `4m`, `6h`, `2d`.
pub fn fmt_age(s: u64) -> String {
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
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

/// Paths truncate left: `…_.default-14-3048642062`.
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
            "#{?#{&&:#{&&:#{==:#{@cockpit_claude_pid},7:9},#{==:#{@cockpit_draft},0 7:9}},#{m/r:^(done|error)$,#{@panestate}}},1,0}",
            "'respawn-pane' '-k' '-t' '%5' '-c' '/w/a##b'\\''c;' 'run it' ; 'set-option' '-pqu' '-t' '%5' '@cockpit_draft'",
            "display-message -p -l cockpit-draft-left",
        ]
        .map(String::from);
        assert_eq!(when_no_draft("%5", &args, "7:9", None), Some(want.to_vec()));
        assert!(CLAUDE_RECORD.contains(&DRAFT) && MOD_RECORD.contains(&DRAFT) && !BILL.contains(&DRAFT));
    }
}
