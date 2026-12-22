#!/bin/sh
# The lint of #1861: no payload is piped into a program under test.
# A reader that exits before it reads all of a piped payload leaves the writer an EPIPE, and
# with SIGPIPE ignored, as on GitHub's runners, the writer prints "write error: Broken pipe",
# a stray line to par.sh. The suite hands such a payload over with feed instead. This reads
# run.sh as text, never runs it, and names each pipe into a script under scripts/ or
# tests/adapters/, cockpit-tui or a helper below, whatever writes it. A row that tests how a
# reader takes a slow, paused or held-open stdin keeps its pipe with "# pipe kept: <reason>"
# on any line of the command.
# A here-doc's body is not read: a script run.sh writes that way runs in a shell of its own,
# with no feed, and hands its payloads over with <<<, which bash writes whole before the
# command starts.
# Not seen either: a pipe into a command held in a variable, eval or an alias, into a function
# that is not on the list below, or into a reader in another file; a process substitution; a
# writer that a file or a fifo feeds.
# Usage: tests/run-lint.sh [file], tests/run.sh by default. Exit 1 when a line is named, 2 when the file ends
# inside an open here-doc, quote or command, as a stray << in $(( )) would leave it.
set -u
# The suite's helpers that hand their own stdin to a hook or a program under test. A new
# helper that does so goes on this list, so a pipe into it is refused as well.
helpers='ss_hook av_bg sc_raw stn avctx'
f=${1:-$(dirname "$0")/run.sh}
[ -r "$f" ] || { echo "run-lint: cannot read $f" >&2; exit 2; }
awk -v helpers="$helpers" -v file="$f" '
BEGIN { n = split(helpers, h, " "); for (i = 1; i <= n; i++) hk[h[i]] = 1 }
# reader <text after a pipe>: after a cd, env, its options, timeout and assignments (one whose
# value is a quoted $( ) skips to its ), past the quotes inside it), "$@", "${@:N}" and exec, a script
# under scripts/ or tests/adapters/, cockpit-tui or a listed helper
function reader(t,   w) {
    while (sub(/^([ \t({]|env([ \t]+-u[ \t]*[A-Za-z_0-9]+|[ \t]+-i)*[ \t]|timeout([ \t]+-[a-z][ \t]*[0-9.]+)*[ \t]+[0-9.]+[smh]?[ \t]|[A-Za-z_][A-Za-z0-9_]*=("\$\([^)]*\)"|"[^"]*"|'"'"'[^'"'"']*'"'"'|[^ \t"'"'"']*)[ \t]|"\$@"[ \t]|"\$\{@:[0-9]+\}"[ \t]|exec[ \t]|cd[ \t]+[^ \t]+[ \t]*\001)/, "", t)) ;
    if (t ~ /^"?[^ \t"]*(scripts|tests\/adapters)\//) return 1
    if (t ~ /^"?\$\{?COCKPIT_TUI_BIN\}?"?([ \t;)]|$)/ || t ~ /^"?[^ \t"]*cockpit-tui"?([ \t;)]|$)/) return 1
    w = t; sub(/[ \t;)].*/, "", w)
    return w in hk
}
function check(   t, s, k, i) {
    if (raw ~ /# pipe kept:[ \t]*[^ \t]/) return
    t = text
    gsub(/\|\|/, "\001", t); gsub(/&&/, "\001", t)
    k = split(t, s, "|")
    for (i = 1; i < k; i++) {
        if (reader(s[i + 1])) {
            print file ":" ln ": " first; bad++; return
        }
    }
}
# mask <line>: the line with each | and < inside quotes, and each escaped character, made a _,
# and its comment cut. An ANSI-C string (a dollar sign before its quote), where a backslash
# escapes the quote, is all _. A $( in double quotes opens unquoted text again, up to its ).
# The quote the line ends in, if any, carries on to the next line.
function mask(s,   o, i, ch) {
    o = ""
    for (i = 1; i <= length(s); i++) {
        ch = substr(s, i, 1)
        if (q == "" && ch == "\\") { o = o (i < length(s) ? "__" : ch); i++; continue }
        if (q == "" && substr(s, i, 2) == "$\047") { q = "$"; o = o "__"; i++; continue }
        if (q == "$") { if (ch == "\\") i++; else if (ch == "\047") q = ""; o = o "_"; continue }
        if (q == "\"" && ch == "\\") { o = o "__"; i++; continue }
        if (q == "\"" && substr(s, i, 2) == "$(") { st[++sp] = q; dp[sp] = 0; q = ""; o = o "$("; i++; continue }
        if (q == "" && ch == "(") dp[sp]++
        if (q == "" && ch == ")") { if (dp[sp] > 0) dp[sp]--; else if (sp > 0) q = st[sp--] }
        if (q == "" && ch == "#" && (i == 1 || substr(s, i - 1, 1) ~ /[ \t]/)) break
        if (q == "" && (ch == "'"'"'" || ch == "\"")) q = ch
        else if (ch == q) q = ""
        else if (q != "" && ch ~ /[|<]/) ch = "_"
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
    # A line that ends in | && || goes on, past blank and comment lines, as bash reads it.
    if (c ~ /\\$/) { sub(/\\$/, "", c); cont = 1 } else if (c ~ /(\||&&)[ \t]*$/ || (pipe && c ~ /^[ \t]*$/)) cont = 1
    pipe = c ~ /(\||&&)[ \t]*$/ || (pipe && c ~ /^[ \t]*$/)
    text = text " " c
    if (c ~ /<<-?[ \t]*["'"'"'\\]?[A-Za-z_][A-Za-z_0-9]*/ && c !~ /<<</) {
        delim = c; sub(/.*<<-?[ \t]*["'"'"'\\]?/, "", delim); sub(/[^A-Za-z_0-9].*/, "", delim)
    }
    if (!cont) { check(); text = "" }
}
END {
    if (delim != "" || text != "") {
        print "run-lint: " file " ends inside an open here-doc, quote or command" > "/dev/stderr"; exit 2
    }
    if (bad) { print "run-lint: " bad " line(s) pipe a payload; use feed (#1861) or mark \"# pipe kept: <reason>\"" > "/dev/stderr"; exit 1 }
}
' "$f"
