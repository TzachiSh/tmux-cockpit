#!/bin/sh
# The lint of #1861: no payload is piped from printf, echo or cat into a program under test.
# A reader that exits before it reads all of a piped payload leaves the writer an EPIPE, and
# with SIGPIPE ignored, as on GitHub's runners, the writer prints "write error: Broken pipe",
# a stray line to par.sh. The suite hands such a payload over with feed instead. This reads
# run.sh as text, never runs it, and names each line that pipes one of those producers into
# a script under scripts/, cockpit-tui, head or a helper below. A row that tests how a reader
# takes a slow or held-open stdin keeps its pipe with a trailing "# pipe kept: <reason>".
# A here-doc's body is not read: a script run.sh writes that way runs in a shell of its own,
# with no feed, and hands its payloads over with <<<, which bash writes whole before the
# command starts.
# Usage: tests/run-lint.sh [file], tests/run.sh by default. Exit 1 when a line is named.
set -u
# The suite's helpers that hand their own stdin to a hook or a program under test. A new
# helper that does so goes on this list, so a pipe into it is refused as well.
helpers='ss_hook av_bg sc_raw stn avctx'
f=${1:-$(dirname "$0")/run.sh}
[ -r "$f" ] || { echo "run-lint: cannot read $f" >&2; exit 2; }
awk -v helpers="$helpers" -v file="$f" '
BEGIN { n = split(helpers, h, " "); for (i = 1; i <= n; i++) hk[h[i]] = 1 }
# producer <text before a pipe, from the start of its command>: printf, echo or cat, after
# any ( { ! and assignments
function producer(t) {
    while (sub(/^([ \t({!]|[A-Za-z_][A-Za-z0-9_]*=)/, "", t)) ;
    return t ~ /^(printf|echo|cat)([ \t]|$)/
}
# group <text before a pipe>: the close of a { } or ( ) group, with its redirections. What the
# group writes is a payload, whichever commands in it write.
function group(t) {
    return t ~ /^[ \t]*[})]([ \t]*[0-9]*[<>]&?[^ \t<>]*)*[ \t]*$/
}
# reader <text after a pipe>: after a cd, env, its options, timeout and assignments (one whose
# value is a quoted $( ) skips to its ), past the quotes inside it), a script
# under scripts/, cockpit-tui, head or a listed helper
function reader(t,   w) {
    while (sub(/^([ \t({]|env([ \t]+-u[ \t]*[A-Za-z_0-9]+|[ \t]+-i)*[ \t]|timeout([ \t]+-[a-z][ \t]*[0-9.]+)*[ \t]+[0-9.]+[smh]?[ \t]|[A-Za-z_][A-Za-z0-9_]*=("\$\([^)]*\)"|"[^"]*"|'"'"'[^'"'"']*'"'"'|[^ \t"'"'"']*)[ \t]|"\$@"[ \t]|cd[ \t]+[^ \t]+[ \t]*\001)/, "", t)) ;
    if (t ~ /^"?(\$DIR|\$\{DIR\})\/(scripts|tests\/adapters)\// || t ~ /^"?[^ \t"]*scripts\//) return 1
    if (t ~ /^"?(\$COCKPIT_TUI_BIN|\$\{COCKPIT_TUI_BIN\})/ || t ~ /^"?[^ \t"]*cockpit-tui"?([ \t;)]|$)/) return 1
    w = t; sub(/[ \t;)].*/, "", w)
    return w == "head" ? 2 : (w in hk)
}
# inner <text>: the text after its last ( that no ) closes, so a pipe inside $( ) is
# weighed against the command it starts with there
function inner(t,   i, n, at) {
    n = 0
    for (i = 1; i <= length(t); i++) {
        if (substr(t, i, 1) == "(") at[++n] = i
        else if (substr(t, i, 1) == ")" && n > 0) n--
    }
    return n > 0 ? substr(t, at[n] + 1) : t
}
function check(   t, s, k, i, left, here, fed, r) {
    if (raw ~ /# pipe kept:[ \t]*[^ \t]/) return
    t = text
    gsub(/\|\|/, "\001", t); gsub(/&&/, "\001", t)
    k = split(t, s, "|")
    for (i = 1; i < k; i++) {
        left = inner(s[i]); sub(/.*[;\001]/, "", left)
        # A filter (sed, tr) between passes its writer on: the reader cuts the filter off, and
        # the writer with it. head is named only right after the writer, as a filter before it
        # is text work on a value the suite already holds.
        here = (i == 1 || left != s[i]) && (producer(left) || group(left))
        if (i == 1 || left != s[i]) fed = here
        r = reader(s[i + 1])
        if ((r == 1 && fed) || (r == 2 && here)) {
            print file ":" ln ": " first; bad++; return
        }
    }
}
# mask <line>: the line with each | ; & and # inside quotes made a _, and its comment cut.
# A $( in double quotes opens unquoted text again, up to its ). The quote the line ends in, if
# any, carries on to the next line.
function mask(s,   o, i, ch) {
    o = ""
    for (i = 1; i <= length(s); i++) {
        ch = substr(s, i, 1)
        if (q == "" && ch == "\\") { o = o substr(s, i, 2); i++; continue }
        if (q == "\"" && ch == "\\") { o = o "__"; i++; continue }
        if (q == "\"" && substr(s, i, 2) == "$(") { st[++sp] = q; dp[sp] = 0; q = ""; o = o "$("; i++; continue }
        if (q == "" && ch == "(") dp[sp]++
        if (q == "" && ch == ")") { if (dp[sp] > 0) dp[sp]--; else if (sp > 0) q = st[sp--] }
        if (q == "" && ch == "#" && (i == 1 || substr(s, i - 1, 1) ~ /[ \t]/)) break
        if (q == "" && (ch == "'"'"'" || ch == "\"")) q = ch
        else if (ch == q) q = ""
        else if (q != "" && ch ~ /[|;&#]/) ch = "_"
        o = o ch
    }
    return o
}
{
    line = $0
    if (delim != "") { d = line; sub(/^\t+/, "", d); if (d == delim) delim = ""; next }
    if (text == "") { ln = NR; first = line; raw = "" }
    raw = raw " " line
    c = mask(line)
    cont = q != ""
    if (c ~ /\\$/) { sub(/\\$/, "", c); cont = 1 } else if (c ~ /[^|]\|[ \t]*$/) cont = 1
    text = text " " c
    if (q == "" && c ~ /<<-?[ \t]*["'"'"'\\]?[A-Za-z_][A-Za-z_0-9]*/ && c !~ /<<</) {
        delim = c; sub(/.*<<-?[ \t]*["'"'"'\\]?/, "", delim); sub(/[^A-Za-z_0-9].*/, "", delim)
    }
    if (!cont) { check(); text = "" }
}
END { if (bad) { print "run-lint: " bad " line(s) pipe a payload; use feed (#1861) or mark \"# pipe kept: <reason>\"" > "/dev/stderr"; exit 1 } }
' "$f"
