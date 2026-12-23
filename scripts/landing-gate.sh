#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The check runner of every agent (AGENTS.md "Checks"). Without `land` it is
# a validation run: an agent's own checks of its branch. With `land` it is
# the landing gate: run once on the branch rebased onto the latest `main`,
# it advances `main` when everything passed. With `docs-land` it lands a
# branch that changes documentation only, without checks. Every run, of any
# kind, takes one lock for this user on this machine, so only one runs at a
# time.
#
# Usage: scripts/landing-gate.sh [WORD...]
#
# The run goes cheapest first: every part's static checks (fmt, clippy,
# the no_std build, the firmware's fmt, the web front end's check and lint),
# then fw-config, then the tests and builds from the shortest to the
# longest (web, fw-support tests, firmware images, host tests, the serial
# step, Miri). The first failure ends it.
#
# Parts, on by default:
#
#   fw-config  the build tool's resolve lines (check-fw-config.sh)
#   host       `check-host.sh lint` (fmt, clippy, the no_std build, always
#              in full), then later its tests: without land
#              `check-host.sh tests` (`cargo test-quick`, doc-tests); with
#              land `check-host.sh tests gate affected` (`cargo test-gate`
#              on the tests selected by change, see below; doc-tests in
#              full), then the serial
#              step `cargo test-realtime` alone on the same selection,
#              skipped when the selection holds none of its tests
#
# Tests selected by change (scripts/affected-filter.sh, compared with
# main): the tests of the crates the branch changed and of every crate
# that depends on them, less the sweeps (.config/sweep-tier.txt) none of
# whose inputs changed. A crate's Cargo.toml, a changed path outside
# `crates/` that is not documentation (what docs-land accepts), or no
# change at all, selects every test; documentation only selects none. The summary says what was selected and why.
#
# Words:
#
#   no-fw-config, no-host  leave that part out (e.g. a documentation-only
#            change); refused with land
#   affected without land: `cargo test-quick` on the tests selected by
#            change (check-host.sh tests affected), for iterating; with land it is
#            what land does anyway
#   full     every host test, no selection: `check-host.sh tests gate`, then the
#            whole serial step `cargo test-realtime`; with land at the
#            landing gate, without land as a validation run (the nightly
#            run on main: docs/development.md "Tests selected by change")
#   fw       the normal firmware checks (check-fw.sh lint, then tests,
#            then images)
#   fw-full  every firmware variation (as fw, the images with `full`;
#            instead of fw)
#   web      the web front end (check-web.sh lint, then tests)
#   miri     both Miri lines (check-miri.sh); with land, required when the
#            branch touches what they cover (MIRI_PATHS below): the gate
#            refuses to start without it or skip-miri
#   skip-miri  run no Miri and do not refuse for Miri's paths: only when the
#            user has said to land this branch without Miri (the summary,
#            and so the report, says Miri was skipped)
#   land     the landing gate: the branch must contain the current `main`,
#            have something to land and an empty working copy; once
#            everything has passed, `main` is advanced to the tested commit
#            (`@-`) while still holding the lock. Nothing else but
#            docs-land moves main.
#   all      fw web miri
#   host, fw-config  the default parts, named explicitly
#   docs-land  a mode of its own, with no other word: lands a branch whose
#            every changed path (both sides of a rename, deletions too) is
#            documentation: a regular file (no symlink) named `*.md`, or
#            `*.txt` outside `crates/`, `fw/`, `web/`, `data/` and `.config/`
#            (tests or builds read such files there; the same definition
#            as the selection's, scripts/affected-filter.sh). Lock, preflight, postflight
#            and the move of main as with land; no part runs. Any other
#            path is refused (exit 3): land such a branch with `land`.
#
# Without land the branch need not be on the current main; what it changed
# is taken against its fork point with main. When every changed file is
# documentation (scripts/affected-filter.sh), the run suggests
# `no-host no-fw-config`.
#
# The lock: a run waits for it (up to 90 minutes, printing the holder) and
# runs once it has it; a waiting land or docs-land run goes before waiting
# runs that do not land. At the end (or on a failure) the run prints the
# mode, the skipped parts, the duration of each part and the total: give
# these to the user in the report. Exit status: 0 passed (and landed with
# land or docs-land); 1 a check failed, or the temporary directory has too few
# free inodes to start; 2 usage; 3 the branch is not ready
# (with land or docs-land: not on the current main, nothing to land, working
# copy not empty, main moved during the run; with docs-land: a changed path
# that is not documentation; any run: conflicted commits, working copy
# changed during the run); 75 the wait for the lock ran out (nothing was
# run); 130 interrupted by a signal (main was not moved).
set -euo pipefail

# The lock protocol (one gate run at a time, land first):
# - LOCK is one file for this user on this machine. The run holds it on its
#   own descriptor 9, which the parts do not get (9>&-): the lock is released
#   when the run exits or is killed, whatever the way, and a process a test
#   leaves behind cannot keep it.
# - The holder writes "pid, start, workspace, words" to LOCK.info (shown to
#   waiters; it is overwritten by the next holder, so a stale one is
#   harmless).
# - A waiting run polls `flock -n` every POLL seconds until it gets the lock
#   or WAIT_LIMIT runs out (exit 75).
# - A land run (land or docs-land: `landing` below), while it waits, keeps
#   a marker LOCK.land.<pid> holding its process start time
#   (/proc/<pid>/stat). A run that does not land does not try the lock
#   while the marker of a live such process exists, so a land run gets the
#   lock when the current holder finishes; at most a run that does not land
#   and tried in the same instant goes first. A marker of a process
#   that is gone (killed with SIGKILL), or whose pid another process now
#   has, is ignored and removed. The land run removes its marker once it
#   holds the lock, and on exit.
# - Runs of the same kind have no order among them.
# - Signals: INT, TERM or HUP to the run alone lets the command in progress
#   finish, then exits 130; to the process group it stops everything. Either
#   way main has not moved. Signals are ignored for the last step of a
#   landing (moving main), so that it cannot be reported as failed after main
#   moved.
LOCK="/tmp/kiseki-landing-gate-$(id -u).lock"
INFO="$LOCK.info"
BUSY=75
WAIT_LIMIT=$((90 * 60))
POLL=5
# Free inodes the temporary directory must have before the checks start.
MIN_INODES=50000

# Normal priority for a landing and every check it runs; a validation run
# keeps the everyday checks' nice (scripts/checks-lib.sh, docs/development.md
# "Test speed").
for arg in "$@"; do [ "$arg" != land ] || export KISEKI_CHECK_NICE=0; done
source "$(dirname "$0")/checks-lib.sh"
cd "$ROOT"

# Paths whose change requires the Miri lines at landing (AGENTS.md "Checks").
MIRI_PATHS=(fw/kiseki-fw-support crates/kiseki-fw-core crates/kiseki-proto
    crates/kiseki-motion-eval crates/kiseki-link crates/kiseki-stage
    scripts/check-miri.sh)
# Where the branch left main: what it changed is taken from here (with land,
# the branch contains main, so this is main).
FORK='heads(::@ & ::main)'

usage() {
    sed -n '/^# Usage:/,/^set -euo/p' "$ROOT/scripts/landing-gate.sh" | sed '$d; s/^# \{0,1\}//' >&2
    exit 2
}
refuse() { echo "landing-gate: $*" >&2; exit 2; }

host=1 fw_config=1 no_host=0 no_fw_config=0 named_host=0 named_fw_config=0
affected=0 full=0 fw="" web=0 miri=0 skip_miri=0 land=0 docs_land=0
for arg in "$@"; do
    case "$arg" in
        host) named_host=1 ;;
        no-host) no_host=1 host=0 ;;
        fw-config) named_fw_config=1 ;;
        no-fw-config) no_fw_config=1 fw_config=0 ;;
        affected) affected=1 ;;
        full) full=1 ;;
        fw) [ "$fw" = full ] || fw=normal ;;
        fw-full) fw=full ;;
        web) web=1 ;;
        miri) miri=1 ;;
        skip-miri) skip_miri=1 ;;
        land) land=1 ;;
        docs-land) docs_land=1 ;;
        all) [ "$fw" = full ] || fw=normal; web=1; miri=1 ;;
        -h | --help | help) usage ;;
        *) echo "landing-gate: unknown word '$arg'" >&2; usage ;;
    esac
done
[ "$miri" = 0 ] || [ "$skip_miri" = 0 ] || refuse "'miri' and 'skip-miri' together"
[ "$named_host" = 0 ] || [ "$no_host" = 0 ] || refuse "'host' and 'no-host' together"
[ "$named_fw_config" = 0 ] || [ "$no_fw_config" = 0 ] || refuse "'fw-config' and 'no-fw-config' together"
[ "$affected" = 0 ] || [ "$host" = 1 ] || refuse "'affected' limits the host tests; not with 'no-host'"
[ "$full" = 0 ] || [ "$host" = 1 ] || refuse "'full' runs every host test; not with 'no-host'"
[ "$full" = 0 ] || [ "$affected" = 0 ] || refuse "'full' runs every test, 'affected' a selection: not both"
# landing: this run moves main (land, or docs-land with no part).
landing=$land word=land
if [ "$docs_land" = 1 ]; then
    [ "$#" -eq 1 ] || refuse "'docs-land' is a mode of its own: no other word with it"
    landing=1 word=docs-land host=0 fw_config=0
fi
if [ "$land" = 1 ]; then
    [ "$no_host" = 0 ] || refuse "'land' runs every part: not with 'no-host'"
    [ "$no_fw_config" = 0 ] || refuse "'land' runs every part: not with 'no-fw-config'"
fi
# The host tests: `select`, selected by change (land, affected), or every
# test (full; the everyday run without either).
select=0
[ "$host" = 0 ] || [ "$full" = 1 ] || { [ "$land" = 0 ] && [ "$affected" = 0 ]; } || select=1

# --- One gate run at a time (the protocol above) ---------------------------
# The start time of process $1 (field 22 of /proc/<pid>/stat); nothing if it
# is gone or a zombie. The command name (field 2) may contain spaces.
start_time() {
    local stat="" f
    { read -r -d '' stat <"/proc/$1/stat" || true; } 2>/dev/null
    read -ra f <<<"${stat##*) }"
    [ "${f[0]:-Z}" = Z ] || echo "${f[19]}"
}
land_waiting() {
    local m t
    for m in "$LOCK".land.*; do
        [ -e "$m" ] || continue
        t="$(start_time "${m##*.}")"
        if [ -n "$t" ] && [ "$(cat "$m" 2>/dev/null)" = "$t" ]; then return 0; fi
        rm -f "$m"
    done
    return 1
}
command -v flock >/dev/null || { echo "landing-gate: flock(1) not found (util-linux)" >&2; exit 1; }
true >>"$LOCK" || { echo "landing-gate: cannot create the lock file $LOCK" >&2; exit 1; }
exec 9>>"$LOCK"
# For the whole run: bash acts on a trapped signal once the running command
# has ended, so a signal to this process alone does not leave a check running
# without the lock.
trap 'exit 130' INT TERM HUP
marker=""
if [ "$landing" = 1 ]; then
    marker="$LOCK.land.$$"
    trap 'rm -f "$marker"' EXIT
    # Moved into place: a waiter never sees a marker without its content.
    start_time $$ >"$LOCK.new.$$"
    mv "$LOCK.new.$$" "$marker"
fi
deadline=$((SECONDS + WAIT_LIMIT))
shown=""
while :; do
    if [ "$landing" = 1 ] || ! land_waiting; then
        ! flock -n 9 || break
        why="holder: $(cat "$INFO" 2>/dev/null || echo "unknown")"
    else
        why="a landing is waiting and goes first"
    fi
    if [ "$SECONDS" -ge "$deadline" ]; then
        cat >&2 <<EOF

landing-gate: gave up after $(fmt_secs "$WAIT_LIMIT") waiting for the lock. Nothing was run.
  $why
Another gate run is still going. Run this same command again later; with
'land', first check whether main moved (jj log -r main) and rebase if it did.
EOF
        exit "$BUSY"
    fi
    if [ "$why" != "$shown" ]; then
        echo "landing-gate: $(date +%T) waiting for the lock (up to $(fmt_secs "$WAIT_LIMIT") in all); $why" >&2
        shown="$why"
    fi
    sleep "$POLL"
done
[ -z "$marker" ] || rm -f "$marker"
started="$(date +%s)"
echo "pid $$, started $(date '+%F %T'), workspace $ROOT, words: ${*:-(none)}" >"$INFO"
# 75 means "the lock wait ran out": no failure of a run may look like it.
trap 'rc=$?; rm -f "$INFO"; [ "$rc" -ne "$BUSY" ] || exit 1' EXIT

jjq() { jj --ignore-working-copy log --no-graph "$@"; }

# --- Preflight -------------------------------------------------------------
jj status >/dev/null # snapshot the working copy once
main_start="$(jjq -r main -T commit_id)"
wc_start="$(jjq -r @ -T commit_id)"
if [ "$landing" = 1 ]; then
    if [ -z "$(jjq -r 'main & ::@' -T commit_id)" ]; then
        cat >&2 <<EOF
landing-gate: the working copy does not contain the current main ($(jjq -r main -T 'commit_id.short()')).
Main has moved since you rebased. Rebase (jj rebase -b <your-bookmark> -d main),
resolve any conflict, and run the gate again.
EOF
        exit 3
    fi
    if [ -z "$(jjq -r 'main..@ ~ empty()' -T commit_id)" ]; then
        echo "landing-gate: nothing between main and the working copy: nothing to land." >&2
        exit 3
    fi
    if [ "$(jjq -r @ -T 'if(empty, "empty")')" != "empty" ]; then
        echo "landing-gate: '$word' needs an empty working copy (the tested commit is @-). Commit first (jj commit)." >&2
        exit 3
    fi
fi
if [ -n "$(jjq -r "($FORK)..@ & conflicts()" -T 'commit_id ++ "\n"')" ]; then
    echo "landing-gate: the branch has conflicted commits (jj log -r 'main..@'); resolve them first." >&2
    exit 3
fi
if [ "$docs_land" = 1 ]; then
    # Every side of every change since main (both sides of a rename,
    # deletions too) that is not documentation, by the affected filter's
    # own definition (`--not-docs`), so the two cannot drift apart.
    not_docs_list="$(KISEKI_AFFECTED_REV=main "$ROOT/scripts/affected-filter.sh" --not-docs)" || {
        echo "landing-gate: could not list what the branch changed (jj diff failed)." >&2
        exit 1
    }
    not_docs=()
    [ -z "$not_docs_list" ] || mapfile -t not_docs <<<"$not_docs_list"
    if [ "${#not_docs[@]}" -gt 0 ]; then
        mapfile -t not_docs < <(printf '%s\n' "${not_docs[@]}" | sort -u)
        {
            echo "landing-gate: 'docs-land' lands documentation only (regular *.md files, *.txt outside"
            echo "crates/ fw/ web/ data/ .config/); the branch also changes:"
            printf '  %s\n' "${not_docs[@]}"
            echo "Land it with 'scripts/landing-gate.sh land' (plus the words for what it touches)."
        } >&2
        exit 3
    fi
fi

# A temporary directory with no inodes left fails tests by the thousand with
# "No space left on device" while df shows free space. (A file system
# without a fixed number of inodes reports a total of 0 or -.)
if [ "$docs_land" = 0 ]; then
    tmp="${TMPDIR:-/tmp}"
    read -r inodes inodes_free < <(df --output=itotal,iavail "$tmp" | tail -n 1) || true
    if [[ "${inodes:-}" =~ ^[1-9][0-9]*$ ]] && [ "$inodes_free" -lt "$MIN_INODES" ]; then
        cat >&2 <<EOF
landing-gate: $tmp has $inodes_free free inodes of $inodes; the checks need $MIN_INODES. Nothing was run.
Remove what fills it (ls $tmp | sed 's/[0-9].*//' | sort | uniq -c | sort -n), then run the gate again.
EOF
        exit 1
    fi
fi

notes=()
note() { notes+=("$1"); say "note: $1"; }
if [ "$(jjq -r "$FORK" -T '"x\n"' | wc -l)" -gt 1 ]; then
    # Criss-cross history. Against main the diff can only be larger.
    note "the branch and main have several latest common ancestors; what changed is taken against main"
    FORK=main
fi
changed="$(jj --ignore-working-copy diff --from "$FORK" --to @ --name-only)"
touches() { grep -qE "^($(IFS='|'; echo "$*"))(/|$)" <<<"$changed"; }
miri_touched=0
touches "${MIRI_PATHS[@]}" && miri_touched=1
if [ "$land" = 1 ] && [ "$miri" = 0 ] && [ "$skip_miri" = 0 ] && [ "$miri_touched" = 1 ]; then
    cat >&2 <<EOF
landing-gate: the branch touches what Miri covers (${MIRI_PATHS[*]}).
Add the word 'miri', or 'skip-miri' only if the user said to land without Miri.
EOF
    exit 2
fi
[ "$docs_land" = 1 ] || [ -n "$fw" ] || ! touches fw || note "the branch touches fw/ and 'fw' was not given; add it if the change touches what fw/ builds"
[ "$docs_land" = 1 ] || [ "$web" = 1 ] || ! touches web crates/kiseki-api crates/kiseki-telemetry \
    || note "the branch touches web/, kiseki-api or kiseki-telemetry and 'web' was not given"
# The affected filter compares with the same fork point as above (a
# validation run keeps a KISEKI_AFFECTED_REV of the caller's);
# check-host.sh asks it again (same revisions, same answer).
if [ "$land" = 1 ]; then
    export KISEKI_AFFECTED_REV="$FORK"
else
    export KISEKI_AFFECTED_REV="${KISEKI_AFFECTED_REV:-$FORK}"
fi
selection="" why=()
if [ "$docs_land" = 0 ] && [ "$host$fw_config" != 00 ]; then
    why_file="$(mktemp)"
    selection="$("$ROOT/scripts/affected-filter.sh" 2>"$why_file" || true)"
    mapfile -t why <"$why_file"
    rm -f "$why_file"
fi
[ "$land" = 1 ] || [ "$selection" != none ] || note "the branch changes documentation only; 'no-host no-fw-config' would skip those parts"

if [ "$docs_land" = 1 ]; then
    mode="docs-only landing (docs-land)"
elif [ "$land" = 1 ]; then
    mode="landing (land)"
else
    mode="validation (no land; main is not moved)"
fi
# What the host part runs, from the same filter check-host.sh asks.
host_label="check-host tests (cargo test-quick, doc-tests)"
tests_line="every test except the slow ones and the serial step's (cargo test-quick)"
if [ "$land" = 1 ] || [ "$full" = 1 ]; then
    host_label="check-host tests gate (cargo test-gate, doc-tests)"
    tests_line="every test (full)"
fi
if [ "$select" = 1 ]; then
    case "$selection" in
        none) limit="no tests, no doc-tests (documentation only)"
            tests_line="selected by change: none (documentation only; no doc-tests either)" ;;
        "") limit="every test (the change cannot be limited to crates)"
            tests_line="selected by change: every test (the change cannot be limited to crates)" ;;
        *) limit="the tests selected by change: $selection; doc-tests in full"
            tests_line="selected by change: $selection; doc-tests in full" ;;
    esac
    if [ "$land" = 1 ]; then
        host_label="check-host tests gate affected (cargo test-gate on $limit)"
    else
        mode="$mode, affected"
        host_label="check-host tests affected (cargo test-quick on $limit)"
    fi
fi
[ "$full" = 0 ] || mode="$mode, full"
skipped=()
if [ "$docs_land" = 0 ]; then
    [ "$fw_config" = 1 ] || skipped+=("fw-config (no-fw-config)")
    [ "$host" = 1 ] || skipped+=("host (no-host)")
fi

serial_line=""
# The parts' durations (each part also prints its own steps').
PARTS=()
part() {
    local label="$1" t=$SECONDS
    shift
    "$@" 9>&- || { PARTS+=("$((SECONDS - t))"$'\t'"$label (FAILED)"); return 1; }
    PARTS+=("$((SECONDS - t))"$'\t'"$label")
}
gate_summary() {
    local line
    {
        printf '\nlanding-gate durations:\n'
        for line in "${PARTS[@]}"; do
            printf '  %10s  %s\n' "$(fmt_secs "${line%%$'\t'*}")" "${line#*$'\t'}"
        done
        printf '  %10s  total\n' "$(fmt_secs $(($(date +%s) - started)))"
        printf '  mode: %s\n' "$mode"
        if [ "$host" = 1 ] && [ "$docs_land" = 0 ]; then
            printf '  tests: %s\n' "$tests_line"
            if [ "$select" = 1 ]; then
                for line in "${why[@]}"; do
                    printf '    %s\n' "$line"
                done
            fi
            [ -z "$serial_line" ] || printf '  serial step: %s\n' "$serial_line"
        fi
        for line in "${notes[@]}"; do
            printf '  note: %s\n' "$line"
        done
        if [ "${#skipped[@]}" -gt 0 ]; then
            printf '  skipped: %s\n' "$(IFS=,; echo "${skipped[*]}" | sed 's/,/, /g')"
        fi
        if [ "$docs_land" = 1 ]; then
            printf '  checks: none (documentation only)\n'
        elif [ "$skip_miri" = 1 ]; then
            printf '  Miri: skipped (skip-miri)\n'
        elif [ "$miri" = 1 ]; then
            :
        elif [ "$miri_touched" = 1 ]; then
            printf "  Miri: not run (the branch touches what it covers: the landing gate needs 'miri')\n"
        else
            printf '  Miri: not run (the branch does not touch what it covers)\n'
        fi
    } >&2
}
failed() {
    gate_summary
    if [ "$landing" = 1 ]; then
        printf '\nlanding-gate: FAILED after %s. main was not moved.\n' "$(fmt_secs $(($(date +%s) - started)))" >&2
    else
        printf '\nlanding-gate: FAILED after %s (validation).\n' "$(fmt_secs $(($(date +%s) - started)))" >&2
    fi
    echo "Fix the failure (in the commits it belongs to), then run the gate again." >&2
}
trap 'rc=$?; [ "$rc" -eq 0 ] || failed; rm -f "$INFO"; [ "$rc" -ne "$BUSY" ] || exit 1' EXIT

if [ "$docs_land" = 1 ]; then
    say "landing-gate, $mode, on $(jjq -r @ -T 'commit_id.short()') (main $(jjq -r main -T 'commit_id.short()')): every changed path is documentation; no checks run"
else
    say "landing-gate, $mode, on $(jjq -r @ -T 'commit_id.short()') (main $(jjq -r main -T 'commit_id.short()')): fw-config=$fw_config host=$host selected=$select full=$full fw=${fw:-no} web=$web miri=$miri skip-miri=$skip_miri"
    if [ "$select" = 1 ]; then
        printf '  tests: %s\n' "$tests_line" >&2
        [ "${#why[@]}" -eq 0 ] || printf '    %s\n' "${why[@]}" >&2
    fi
fi

# --- The checks ------------------------------------------------------------
# Cheapest first, so that a run fails as early as it can: every part's
# static checks (formatting, lints, the no_std build: seconds to a minute),
# then the build tool's resolve lines (about half a minute), then the tests
# and builds from the shortest to the longest: the web tests and build, the
# fw-support tests, the firmware images, the host tests, the serial step,
# Miri.
[ "$host" = 0 ] || part "check-host lint (fmt, filter self-test, clippy, no_std)" "$ROOT/scripts/check-host.sh" lint
[ -z "$fw" ] || part "check-fw lint (fmt, guard self-tests)" "$ROOT/scripts/check-fw.sh" lint
[ "$web" = 0 ] || part "check-web lint (npm ci, check, lint)" "$ROOT/scripts/check-web.sh" lint
[ "$fw_config" = 0 ] || part "check-fw-config" "$ROOT/scripts/check-fw-config.sh"
[ "$web" = 0 ] || part "check-web tests (test, build)" "$ROOT/scripts/check-web.sh" tests
[ -z "$fw" ] || part "check-fw tests (fw-support)" "$ROOT/scripts/check-fw.sh" tests
case "$fw" in
    normal) part "check-fw images (normal)" "$ROOT/scripts/check-fw.sh" images ;;
    full) part "check-fw images full" "$ROOT/scripts/check-fw.sh" images full ;;
esac
# The serial step's own tests among the selection: how many (nextest's
# list of the realtime profile, intersected with the filter; the test
# binaries are built by then). A failing list runs the step.
serial_count() {
    local out
    out="$(timeout 600 cargo nextest list --workspace --profile realtime -E "$selection" \
        --message-format oneline 2>/dev/null)" || { echo unknown; return; }
    grep -c . <<<"$out" || true
}
# In a subshell, so that a failing step returns to part() instead of exiting.
realtime() {
    (
        SCRIPT_NAME=test-realtime SCRIPT_START=$SECONDS
        if [ "$#" -gt 0 ]; then step cargo test-realtime -E "$1"; else step cargo test-realtime; fi
    )
}
if [ "$land" = 1 ] || [ "$full" = 1 ]; then
    if [ "$select" = 1 ]; then
        part "$host_label" "$ROOT/scripts/check-host.sh" tests gate affected
    else
        part "$host_label" "$ROOT/scripts/check-host.sh" tests gate
    fi
    if [ "$select" = 0 ] || [ -z "$selection" ]; then
        serial_line="every test of the serial step"
        part "cargo test-realtime (serial step)" realtime
    elif [ "$selection" = none ]; then
        serial_line="skipped: documentation only"
    else
        n="$(serial_count)"
        if [ "$n" = 0 ]; then
            serial_line="skipped: the selection holds none of its tests"
        else
            serial_line="the selection's tests of the serial step ($n)"
            part "cargo test-realtime -E <selection> (serial step)" realtime "$selection"
        fi
    fi
elif [ "$host" = 1 ] && [ "$select" = 1 ]; then
    part "$host_label" "$ROOT/scripts/check-host.sh" tests affected
elif [ "$host" = 1 ]; then
    part "$host_label" "$ROOT/scripts/check-host.sh" tests
fi
[ "$miri" = 0 ] || part "check-miri" "$ROOT/scripts/check-miri.sh"

# --- Postflight ------------------------------------------------------------
jj status >/dev/null
if [ "$landing" = 1 ] && [ "$(jjq -r main -T commit_id)" != "$main_start" ]; then
    echo "landing-gate: main moved during the run (a landing without the gate?). Rebase and run the gate again." >&2
    exit 3
fi
if [ "$(jjq -r @ -T commit_id)" != "$wc_start" ]; then
    echo "landing-gate: the working copy changed during the run; what passed is not what is there. Run the gate again." >&2
    exit 3
fi

# The tested commit: @- when the working copy is the usual empty commit.
if [ "$(jjq -r @ -T 'if(empty, "empty")')" = "empty" ]; then tested_rev=@-; else tested_rev=@; fi
tested="$(jjq -r "$tested_rev" -T 'commit_id.short()')"
gate_summary
if [ "$landing" = 1 ]; then
    passed="landing gate PASSED"
    [ "$docs_land" = 0 ] || passed="$passed (docs-land)"
    say "$passed in $(fmt_secs $(($(date +%s) - started))) on $tested"
    trap '' INT TERM HUP # from here on the outcome must be reported as it is
    step jj bookmark set main -r "$tested"
    say "landed: main is now $tested. Now delete the bookmark (jj bookmark delete <name>), forget the workspace (jj workspace forget <name>) and remove its directory."
else
    say "validation PASSED in $(fmt_secs $(($(date +%s) - started))) on $tested (not landed: only 'land' and 'docs-land' move main)"
fi
