#!/usr/bin/env bash
# tmux-cockpit bootstrap -- a working tmux on a machine that has nothing.
#
#   ./bootstrap.sh             ask before each step
#   ./bootstrap.sh --yes       take every default, ask nothing
#   ./bootstrap.sh --check     run install.sh --check (the doctor) and exit
#   ./bootstrap.sh --dry-run   print what would happen, change nothing
#   ./bootstrap.sh --no-sudo   call no sudo: the tmux build compiles libevent and ncurses too
#   ./bootstrap.sh --help
# Lines 2-10 are the --help text. Every step is skippable and idempotent: a rerun upgrades.
set -uo pipefail

# The plugin root holds the REAL file: `me` follows any chain of links, a relative
# target read from its own link's folder (#1290).
me=${BASH_SOURCE[0]}; case $me in (*/*) ;; (*) me=./$me ;; esac
[ -L "$me" ] && me=$(n=0
    while [ -L "$me" ] && [ $((n += 1)) -le 40 ] && t=$(readlink "$me"); do
        case $t in (/*) me=$t ;; (*) me=${me%/*}/$t ;; esac; done; printf %s "$me")
DIR="$(cd -P "$(dirname "$me")" && pwd)"

# cockpit loads on tmux 3.8 and warns: a menu can crash it, and 3.8a has the fix (#2995).
TMUX_BUILD=3.8a
# None of the three tarballs the build fetches comes with a published sha256, so each pin is
# the sha256 of its release tarball. tmux's matches Homebrew's formula and the digest
# GitHub lists for the release's file (#2995). --no-sudo builds the other two into tmux, and theirs are of the
# tarballs whose signatures verified (#189).
TMUX_SHA256=fabf29af2d69e2760f3d07aed912f281907290a25ec4459e31e4b8cff154d0c9
LIBEVENT_V=2.1.12-stable
LIBEVENT_SHA256=92e6de1be9ec176428fd2367677e61ceffc2ee1cb119035037a27d346b0403bb
NCURSES_V=6.5
NCURSES_SHA256=136d91bc269a9a5785e5f9e980bc76ab57428f604ce3e5a5a90cebc767971cc6

USAGE='usage: bootstrap.sh [--yes] [--dry-run] [--no-sudo] [--check]'
assume_yes=0 dry=0 check=0 nosudo=0
for a in "$@"; do case "$a" in
    "") ;;
    --yes|-y)  assume_yes=1 ;;
    --check)   check=1 ;;
    --dry-run) dry=1 ;;
    --no-sudo) nosudo=1 ;;
    --help|-h) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) printf 'unknown option: %s\n\n%s\n' "$a" "$USAGE" >&2; exit 2 ;;
esac; done
[ "$check" -eq 1 ] && [ $((dry + assume_yes + nosudo)) -gt 0 ] && {
    printf -- '--check runs alone\n\n%s\n' "$USAGE" >&2; exit 2; }
[ "$check" -eq 1 ] && exec "$DIR/install.sh" --check

did=() skipped=() failed=()
note()  { printf '  %s\n' "$*"; }
step()  { printf '\n== %s ==\n' "$*"; }
run() {  # run <description> <command...>
    local what=$1; shift
    if [ "$dry" -eq 1 ]; then printf '  would: %s\n' "$what"; return 0; fi
    if "$@" >/dev/null 2>&1; then did+=("$what"); printf '  ok:    %s\n' "$what"; return 0
    else failed+=("$what"); printf '  FAIL:  %s\n' "$what" >&2; return 1; fi
}

# With no tty the default is taken: a question nobody can answer must not hang.
ask() {  # ask <question> <default y|n>
    local q=$1 def=${2:-y} reply
    if [ "$assume_yes" -eq 1 ] || [ ! -t 0 ]; then [ "$def" = y ]; return; fi
    read -r -p "$q [$([ "$def" = y ] && echo 'Y/n' || echo 'y/N')] " reply || return 1
    case "${reply:-$def}" in [Yy]*) return 0 ;; *) return 1 ;; esac
}

have() { command -v "$1" >/dev/null 2>&1; }

# shellcheck source=scripts/lib/vnum.sh
. "$DIR/scripts/lib/vnum.sh" || exit 1
# shellcheck source=scripts/lib/bound.sh
. "$DIR/scripts/lib/bound.sh" || exit 1
# shellcheck source=scripts/lib/confline.sh
. "$DIR/scripts/lib/confline.sh" || exit 1
# shellcheck source=scripts/lib/tmpdir.sh
. "$DIR/scripts/lib/tmpdir.sh" || exit 1
# shellcheck source=scripts/lib/eol.sh
. "$DIR/scripts/lib/eol.sh" || exit 1
# shellcheck source=scripts/lib/claudedir.sh
. "$DIR/scripts/lib/claudedir.sh" || exit 1
# shellcheck source=scripts/lib/sha256.sh
. "$DIR/scripts/lib/sha256.sh" || exit 1
# shellcheck source=scripts/lib/download.sh
. "$DIR/scripts/lib/download.sh" || exit 1
# The plugins go where tpm installs and runs them, by tpm's own rule: the XDG tmux folder's
# plugins when an XDG tmux.conf is there, else ~/.tmux/plugins. A folder picked any other way
# left tpm installing a second copy in its own (#1310).
cockpit_conf_tpm_where; PLUGINS=$cockpit_tpm_dir

# ---------------------------------------------------------------- packages ---
# An unknown package manager is not an error: the user installs the missing tools by hand.
PKG="" PKG_INSTALL=""
if   have apt-get; then PKG=apt;    PKG_INSTALL="sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq"
elif have dnf;     then PKG=dnf;    PKG_INSTALL="sudo dnf install -y -q"
elif have pacman;  then PKG=pacman; PKG_INSTALL="sudo pacman -S --noconfirm --needed"
elif have zypper;  then PKG=zypper; PKG_INSTALL="sudo zypper -n install"
elif have brew;    then PKG=brew;   PKG_INSTALL="brew install"
fi

# name:command:why -- the command is tested, since names differ between distros.
PACKAGES=(
    "git:git:cloning the plugins"
    "tmux:tmux:the whole point"
    "jq:jq:merging the Claude Code hooks"
)

step "packages"
missing=()
for p in "${PACKAGES[@]}"; do
    IFS=: read -r name cmd why <<<"$p"
    if have "$cmd"; then note "have   $name"; else missing+=("$name"); note "MISSING $name -- $why"; fi
done
if [ ${#missing[@]} -eq 0 ]; then
    skipped+=("packages: all present")
elif [ -z "$PKG" ]; then
    note "no known package manager; install by hand: ${missing[*]}"
    skipped+=("packages: no package manager")
elif [ "$nosudo" -eq 1 ] && [ "${PKG_INSTALL%% *}" = sudo ]; then
    note "--no-sudo: install by hand: ${missing[*]}"
    skipped+=("packages: --no-sudo")
elif ask "install ${missing[*]} with $PKG?" y; then
    # One call, so the set resolves together behind one password prompt.
    run "install ${missing[*]}" bash -c "$PKG_INSTALL ${missing[*]}"
else
    skipped+=("packages")
fi

# -------------------------------------------------------------- temp dirs ----
# The tmux build and the revdiff fetch each work in a temp dir, removed however the script ends:
# a RETURN trap does not run when a signal kills the shell (#1417). The dir is the script's tmp,
# which in_own_tmpdir empties when the step returns and the EXIT trap removes if it is still
# set. A signal sent to this pid alone waits for the command in the foreground: bash runs a
# trap only once that command ends.
tmp=''
bootstrap_rm() { rm -rf -- ${tmp:+"$tmp"}; }
cleanup_traps bootstrap_rm
# Runs the step with tmp a fresh dir of the user's own, taken only when it is one, as the rm
# removes it (#947), and removes the dir when the step returns. A dry run makes no dir: the step
# only prints what it would do.
in_own_tmpdir() {             # <what> <step> [args...]
    [ "$dry" -eq 0 ] || { shift; "$@"; return; }
    own_tmpdir tmp || {
        printf '  FAIL:  no temp dir for %s (own_tmpdir: %s)\n' "$1" "$own_tmpdir_why" >&2
        return 1; }
    shift; "$@"; set -- "$?"
    rm -rf -- "$tmp"; tmp=''
    return "$1"
}

# ------------------------------------------------------------------- tmux ----
# tmux ships only a source tarball, so a box whose tmux is older than TMUX_BUILD builds it.
# Downloads <dir>.tar.gz into the temp dir and checks it against its pin.
fetch_src() {                 # <dir> <sha256> <url>
    run "download $1" fetch_url 120 "$tmp/$1.tar.gz" "$3" || return 1
    printf '%s  %s\n' "$2" "$tmp/$1.tar.gz" | sha256_c >/dev/null 2>&1 && return 0
    printf '  FAIL:  %s checksum mismatch -- NOT built\n' "$1" >&2; return 1
}
# Builds <dir> from <dir>.tar.gz in the temp dir and installs it into <prefix>. The paths are
# arguments, not text in the command: a ' in TMPDIR or HOME broke the string.
build_src() {                 # <what> <dir> <prefix> [configure args...]
    local what=$1; shift
    run "$what" bash -c 'cd -- "$1" && tar xzf "$2.tar.gz" && cd "$2" &&
        ./configure --prefix="$3" "${@:4}" &&
        make -j"$(nproc 2>/dev/null || echo 2)" && make install' _ "$tmp" "$@"
}
# --no-sudo (#189): libevent and ncurses, static, in the temp dir, for tmux to link in, so no
# -dev package is needed. ncurses reads the system's terminfo, and --disable-db-install keeps its
# make install from writing there, which fails without root where tic is installed. configure splits its flags at
# a blank, so a temp dir holding one would lose them: refused before anything is fetched.
build_tmux_libs() {
    local gh=${COCKPIT_GITHUB:-https://github.com}/libevent/libevent/releases/download
    if [ "$dry" -eq 1 ]; then
        printf '  would: build libevent %s and ncurses %s for it, in a temp dir\n' \
            "$LIBEVENT_V" "$NCURSES_V"
        return 0
    fi
    case $tmp in *[[:space:]]*)
        printf '  FAIL:  --no-sudo cannot build in %s: configure splits' "$tmp" >&2
        printf ' a path at a blank. Set TMPDIR to a folder without one.\n' >&2
        return 1 ;;
    esac
    fetch_src "libevent-$LIBEVENT_V" "$LIBEVENT_SHA256" \
        "$gh/release-$LIBEVENT_V/libevent-$LIBEVENT_V.tar.gz" &&
    fetch_src "ncurses-$NCURSES_V" "$NCURSES_SHA256" \
        "https://ftp.gnu.org/gnu/ncurses/ncurses-$NCURSES_V.tar.gz" &&
    build_src "build libevent $LIBEVENT_V" "libevent-$LIBEVENT_V" "$tmp/deps" \
        --disable-shared --enable-static --disable-openssl --disable-samples \
        --disable-libevent-regress &&
    build_src "build ncurses $NCURSES_V" "ncurses-$NCURSES_V" "$tmp/deps" \
        --without-shared --without-cxx --without-cxx-binding --without-ada --without-progs \
        --without-tests --without-manpages --enable-widec --disable-pc-files --disable-db-install \
        --with-default-terminfo-dir=/usr/share/terminfo \
        --with-terminfo-dirs=/etc/terminfo:/lib/terminfo:/usr/share/terminfo
}
build_tmux() {
    local deps conf=()
    case "$PKG" in
        apt)    deps="build-essential pkg-config bison libevent-dev libncurses-dev curl" ;;
        dnf)    deps="gcc make pkgconf-pkg-config bison libevent-devel ncurses-devel curl" ;;
        pacman) deps="base-devel libevent ncurses curl" ;;
        zypper) deps="gcc make pkg-config bison libevent-devel ncurses-devel curl" ;;
        *)      deps="" ;;
    esac
    if [ "$nosudo" -eq 1 ]; then
        build_tmux_libs || return 1
        # tmux's configure stops with no yacc, but the 3.8a tarball ships cmd-parse.c newer
        # than cmd-parse.y, so make runs none: YACC=true passes the check (probed with no
        # yacc on the box, #189). These names are the first configure tries, so a system
        # libevent or ncurses never wins over the two just built.
        conf=(YACC=true "LIBEVENT_CORE_CFLAGS=-I$tmp/deps/include"
              "LIBEVENT_CORE_LIBS=$tmp/deps/lib/libevent_core.a"
              "LIBTINFOW_CFLAGS=-I$tmp/deps/include/ncursesw -I$tmp/deps/include"
              "LIBTINFOW_LIBS=$tmp/deps/lib/libncursesw.a")
    elif [ -n "$deps" ]; then
        run "install the tmux build deps" bash -c "$PKG_INSTALL $deps" || {
            printf "  note:  without sudo, rerun with --no-sudo: it builds tmux's libraries\n"
            return 1; }
    fi
    [ "$dry" -eq 1 ] && { printf '  would: build tmux %s into ~/.local\n' "$TMUX_BUILD"; return 0; }
    fetch_src "tmux-$TMUX_BUILD" "$TMUX_SHA256" \
        "${COCKPIT_GITHUB:-https://github.com}/tmux/tmux/releases/download/$TMUX_BUILD/tmux-$TMUX_BUILD.tar.gz" || return 1
    build_src "build tmux $TMUX_BUILD into ~/.local" "tmux-$TMUX_BUILD" "$HOME/.local" \
        ${conf[@]+"${conf[@]}"}
}

step "tmux version"
v=$(tmux -V 2>/dev/null)
note "found  ${v:-no tmux}"
if [ -n "$v" ] && vnum_ge "${v#tmux }" "$TMUX_BUILD"; then :
elif [ "$PKG" = brew ]; then
    run "upgrade tmux" brew upgrade tmux
elif ask "build tmux $TMUX_BUILD into ~/.local/bin?" y; then
    if in_own_tmpdir 'the tmux build' build_tmux; then
        case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) note "add ~/.local/bin to PATH, before /usr/bin" ;; esac
        hash -r
    else
        failed+=("tmux $TMUX_BUILD")
    fi
elif [ -n "$v" ] && vnum_ge "${v#tmux }" 3.8; then     # cockpit runs on it, and warns
    skipped+=("tmux $TMUX_BUILD: a menu can crash tmux 3.8, see docs/troubleshooting.md")
else
    failed+=("tmux $TMUX_BUILD")
fi

# ---------------------------------------------------------------- plugins ----
# dir:repo, cloned into $PLUGINS/<dir>.
TPM_PLUGINS=(
    "tpm:https://github.com/tmux-plugins/tpm"
    "tmux-sensible:https://github.com/tmux-plugins/tmux-sensible"
    "tmux-yank:https://github.com/tmux-plugins/tmux-yank"
)

# tmux loads each, so the run-shell line in any wires the box. A line that only names
# cockpit.tmux, a comment or another folder's path, does not (#1067). Read before the
# plugins step, as a run line of tpm in them says where tpm goes (#1323).
CONF=''; cfs=()
cockpit_conf_files
for c in "${cockpit_confs[@]}"; do
    [ -r "$c" ] || continue
    [ -n "$CONF" ] || CONF=$c
    cfs+=("$c")
done

step "tmux plugins"
# tpm goes where a run line of tpm runs it, <folder>/tpm for <folder>/tpm/tpm, which can be
# outside tpm's plugin folder: tpm's README clones it into ~/.tmux/plugins/tpm and runs it
# from there, with an XDG tmux.conf too. Any other file that line runs, a distro's tpm among
# them, is not cloned. With no such line, tpm goes into the plugin folder with the rest (#1323).
TPM_DIR=$PLUGINS/tpm tpm_run=''
if [ "${#cfs[@]}" -gt 0 ]; then
    cockpit_conf_tpm "$DIR" "${cfs[@]}" >/dev/null
    tpm_run=$cockpit_tpm_script
fi
case $tpm_run in
    '') ;;
    /*/tpm/tpm) TPM_DIR=${tpm_run%/tpm} ;;
    *) TPM_DIR='' ;;
esac
case $TPM_DIR in
    "$PLUGINS/tpm") tpm_q='' ;;
    '') tpm_q=", all but tpm, which its run line runs from $tpm_run" ;;
    *) tpm_q=", tpm into $TPM_DIR" ;;
esac
if ! have git; then
    note "git is missing; cannot clone anything"
    skipped+=("plugins: no git")
elif ask "clone the ${#TPM_PLUGINS[@]} plugins into $PLUGINS$tpm_q?" y; then
    [ "$dry" -eq 1 ] || mkdir -p "$PLUGINS"
    for p in "${TPM_PLUGINS[@]}"; do
        d=${p%%:*}; url=${p#*:}; to=$PLUGINS/$d
        if [ "$d" = tpm ]; then
            [ -n "$TPM_DIR" ] || { note "not cloning tpm: its run line runs $tpm_run"; continue; }
            to=$TPM_DIR
        fi
        # Never pulled: that would discard a revision the user pinned.
        if [ -d "$to/.git" ]; then note "have   $d"; continue; fi
        run "clone $d" git clone -q --depth 1 "$url" "$to"
    done
else
    skipped+=("plugins")
fi

step "line endings"
# Named, never restored here: the restore overwrites edits to tracked files, and another
# plugin's checkout is the user's to rewrite. install.sh --check gives the command (#188).
if ! have git; then
    note "git is missing; cannot read the checkouts"
else
    eol_dirs "$DIR"; eol_bad=0
    for eol_d in "${eol_list[@]}"; do
        eol_crlf "$eol_d" && [ "$eol_n" -gt 0 ] || continue
        eol_bad=1
        note "CRLF   $eol_d: $(eol_files "$eol_n") git stores with LF;" \
             "run $DIR/install.sh --check"
    done
    [ "$eol_bad" -eq 1 ] || note "have   no CRLF in a checkout"
fi

# ----------------------------------------------------------------- config ----
step "tmux config"
wired=''; wst=1
[ "${#cfs[@]}" -eq 0 ] || { cockpit_conf_wired "$DIR" "${cfs[@]}"; wst=$?; }
[ "$wst" -ne 0 ] || wired=$cockpit_wired
[ -n "$CONF" ] || CONF="$HOME/.tmux.conf"

if [ "$wst" -eq 2 ]; then
    # A run-shell line beside tpm's would load the plugin twice: say so, append nothing.
    note "have   tpm seems to manage cockpit in $cockpit_wired; run install.sh --check"
    skipped+=("config: tpm @plugin line, not confirmed")
elif [ "$wst" -ne 0 ] && [ "${#cfs[@]}" -gt 0 ] && cockpit_conf_mention "$DIR" "${cfs[@]}"; then
    # Any line outside a comment that names the plugin: it may load another copy, and one
    # more line would load two. The append waits for --check and the user (#1067).
    note "have   $cockpit_mention_file line $cockpit_mention_n names cockpit;" \
         "run install.sh --check"
    skipped+=("config: a line names cockpit, not this folder's")
elif [ -n "$wired" ]; then
    note "have   $wired already loads cockpit.tmux"
    # An older line has no quote around the path, and from this folder it might not load
    # (#1046). Nor might '<path>' or "<path>": sh reads the path in them unquoted too (#1303).
    # Said, never rewritten: the config is the user's.
    if cockpit_conf_unquoted_line "$wired" "$DIR"; then
        n=$cockpit_unquoted_n
        if [ "$cockpit_unquoted_form" = bare ]; then
            note "NOTE   line $n of that file has no quotes around the path, and this folder's"
            note "       path holds a character such a line might not carry:" \
                 "the plugin might not load."
        else
            note "NOTE   sh reads the path in line $n of that file unquoted, and that path holds"
            note "       a character such a line might not carry: the plugin might not load."
        fi
        case "$DIR" in
            *[[:cntrl:]]*)
                note "       The path holds a control character, so no line is shown here."
                note "       Move the plugin folder, or see docs/install.md." ;;
            *)  note "       Replace line $n with:"
                note "         $(cockpit_conf_line "$DIR")" ;;
        esac
    fi
    skipped+=("config: already wired")
elif [ ! -e "$CONF" ]; then
    if ask "no tmux config; install the full example to $CONF?" y; then
        run "write $CONF" cp -- "$DIR/examples/full.tmux.conf" "$CONF"
    else
        skipped+=("config")
    fi
else
    # Never rewrite an existing config; one appended line is the smallest change.
    note "$CONF exists and does not load cockpit"
    if ask "append the run-shell line to it? (a backup is kept)" y; then
        if [ "$dry" -eq 1 ]; then
            printf '  would: append run-shell to %s\n' "$CONF"
        else
            # Only the first backup is kept: a later one would carry our edit.
            bak_ok=1; bak_note=" (backup: $CONF.bak)"
            if [ -e "$CONF.bak" ]; then
                bak_note=' (existing backup kept, not overwritten)'
            elif ! cp -- "$CONF" "$CONF.bak"; then
                bak_ok=0
            fi
            if [ "$bak_ok" -eq 1 ] &&
               printf '\n# tmux-cockpit\n%s\n' "$(cockpit_conf_line "$DIR")" >> "$CONF"; then
                did+=("append run-shell to $CONF$bak_note")
                printf '  ok:    appended to %s%s\n' "$CONF" "$bak_note"
                note "the full example config is at $DIR/examples/full.tmux.conf"
            else
                failed+=("append to $CONF")
            fi
        fi
    else
        skipped+=("config")
    fi
fi

# ------------------------------------------------------------ cockpit-tui ----
# Required (#199), so not asked: a release via your gh login, else a source build.
step "cockpit-tui"
if [ "$dry" -eq 1 ]; then printf '  would: run scripts/tui-fetch --required\n'
else "$DIR/scripts/tui-fetch" --required && did+=("cockpit-tui") || failed+=("cockpit-tui"); fi

# --------------------------------------------------------------- commands ----
step "commands"
if ask "link tm, tmux-branch and tmux-open-path into ~/.local/bin?" y; then
    if [ "$dry" -eq 1 ]; then printf '  would: run install.sh\n'
    else "$DIR/install.sh" && did+=("linked commands") || failed+=("install.sh"); fi
else
    skipped+=("commands")
fi

# ------------------------------------------------------------- fetch_tool ----
# An unreachable sums file fails closed; an unreachable asset is only a skip.
fetch_tool() {                # <name> <ver> <asset-url> <sums-url> <path-in-tar>
    local name=$1 ver=$2 asset=$3 sums=$4 path=$5 a depth
    if [ "$dry" -eq 1 ]; then printf '  would: fetch %s %s\n' "$name" "$ver"; return 0; fi
    a=${asset##*/}
    if ! fetch_url 30 "$tmp/sums" "$sums"; then
        printf '  FAIL:  %s checksums unreachable\n' "$name" >&2; return 1
    fi
    if ! fetch_url 120 "$tmp/a.tgz" "$asset"; then
        printf '  skip:  %s (download failed -- offline?)\n' "$name" >&2; return 0
    fi
    # The published name is rewritten so sha256_c checks the bytes that arrived.
    if ! ( cd "$tmp" && grep -E " \*?${a//./\\.}\$" sums |
            sed -E "s| \*?${a//./\\.}\$| a.tgz|" | sha256_c ) >/dev/null 2>&1; then
        printf '  FAIL:  %s checksum mismatch -- NOT installed\n' "$name" >&2; return 1
    fi
    depth=$(( $(printf '%s' "$path" | tr -cd / | wc -c) ))
    if ! tar -xzf "$tmp/a.tgz" -C "$tmp" --strip-components="$depth" "$path" 2>/dev/null; then
        printf '  FAIL:  %s could not extract %s\n' "$name" "$path" >&2; return 1
    fi
    if ! ( mkdir -p "$BIN" && install -m 755 "$tmp/${path##*/}" "$BIN/$name" ); then
        printf '  FAIL:  %s could not install into %s\n' "$name" "$BIN" >&2; return 1
    fi
    printf '  ok:    %s -> %s %s\n' "$name" "$BIN/$name" "$ver"
}

# --------------------------------------------------------------- revdiff ----
# Required: prefix r spawns it. Pinned; a copy at or above the pin
# anywhere on PATH (brew, go install) is left alone. "unknown" is a go install
# build: present, so not replaced.
REVDIFF=1.13.0
step "revdiff"
rv_have=$(revdiff --version 2>/dev/null); rv_have=${rv_have#version: }; rv_have=${rv_have%% *}
BIN="${XDG_BIN_HOME:-$HOME/.local/bin}"
# vnum_ge calls an unparseable word ("unknown", "dev") modern, so those are left alone too.
if [ -n "$rv_have" ] && vnum_ge "$rv_have" 1.13; then
    note "revdiff $rv_have already present"
else
    case "$(uname -s)/$(uname -m)" in
        Linux/x86_64|Linux/amd64)    rv_os=linux_amd64 ;;
        Linux/aarch64|Linux/arm64)   rv_os=linux_arm64 ;;
        *) rv_os='' ;;
    esac
    if [ -z "$rv_os" ]; then
        note "no prebuilt revdiff for $(uname -s)/$(uname -m);" \
             "go install github.com/umputun/revdiff/app@v$REVDIFF"
        skipped+=("revdiff: no prebuilt binary")
    elif ! have curl; then
        note "curl is missing; revdiff not fetched"
        skipped+=("revdiff: no curl")
    elif ask "fetch revdiff $REVDIFF into $BIN?" y; then
        rv_rel="${COCKPIT_GITHUB:-https://github.com}/umputun/revdiff/releases/download/v$REVDIFF"
        in_own_tmpdir revdiff fetch_tool revdiff "$REVDIFF" \
            "$rv_rel/revdiff_${REVDIFF}_$rv_os.tar.gz" "$rv_rel/revdiff_${REVDIFF}_checksums.txt" \
            revdiff || failed+=("fetch revdiff")
    else
        skipped+=("revdiff")
    fi
fi

# ------------------------------------------------------------------ hooks ----
step "Claude Code hooks"
if ! claude_here && ! have claude; then
    note "no $claude_cfg and no claude on PATH -- nothing to wire"
    skipped+=("hooks: no Claude Code")
elif ! have jq; then
    note "jq is required for the merge; the manual block is in the README"
    skipped+=("hooks: no jq")
elif ask "merge the hooks into $claude_cfg/settings.json, install the cockpit-events mod?" y; then
    if [ "$dry" -eq 1 ]; then printf '  would: merge hooks, install the cockpit-events mod\n'
    else "$DIR/install.sh" --hooks && did+=("merged hooks") || failed+=("hook merge"); fi
else
    skipped+=("hooks")
fi

# ---------------------------------------------------------------- summary ----
step "summary"
[ "$dry" -eq 1 ] && note "dry run: nothing above was actually done"
for x in "${did[@]:-}";     do [ -n "$x" ] && printf '  done     %s\n' "$x"; done
for x in "${skipped[@]:-}"; do [ -n "$x" ] && printf '  skipped  %s\n' "$x"; done
for x in "${failed[@]:-}";  do [ -n "$x" ] && printf '  FAILED   %s\n' "$x" >&2; done

if [ "${#failed[@]}" -gt 0 ] && [ -n "${failed[0]:-}" ]; then
    printf '\nSome steps failed. Fix them and re-run: this script is idempotent.\n' >&2
    exit 1
fi

# The tmux just built is not the one this shell runs while another folder comes first on PATH.
v=$(tmux -V 2>/dev/null); v=${v#tmux }
new=$("$HOME/.local/bin/tmux" -V 2>/dev/null); new=${new#tmux }
printf '\nNext:\n'
if [ -n "$new" ] && vnum_ge "$new" "$TMUX_BUILD" && { [ -z "$v" ] || ! vnum_ge "$v" "$TMUX_BUILD"; }; then
    printf '  - tmux %s is in ~/.local/bin, but this shell finds %s. Put ~/.local/bin first on PATH, with\n' \
        "$new" "${v:-no tmux}"
    # shellcheck disable=SC2016  # the line to copy
    printf '    export PATH="$HOME/.local/bin:$PATH" in your shell startup file, and open a new shell.\n'
    v=$new
fi
running_tmux; rc=$?
if [ "$rc" = 1 ]; then
    printf '  - The version of the tmux server that runs is not known: %s.\n' "$UNREAD_WHY"
    printf '    To check it, %s.\n' "${UNREAD_FIX:-run ./bootstrap.sh --check once it answers}"
elif [ "$rc" = 0 ] && ! vnum_ge "$REPLY" "$TMUX_BUILD" && [ -n "$v" ] && vnum_ge "$v" "$TMUX_BUILD"; then
    printf '  - The tmux server that runs is still %s. A restart ends all its sessions, so save the\n' "$REPLY"
    printf '    layout first: tm --save. Go on only when it printed the name of a save and no error.\n'
    printf '    Then run tmux kill-server.\n'
fi
printf '  - Start tmux, then press prefix + I to let tpm fetch anything new.\n'
printf 'Icons are drawn by YOUR terminal font -- if you see boxes, install a\n'
printf 'Nerd Font and select it in the terminal, not on this machine.\n'
