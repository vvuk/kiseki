#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The landing gate (AGENTS.md "Workflow"): run once on the branch rebased
# onto the latest `main`, in the branch's workspace, just before `main` is
# advanced. Only one landing gate runs at a time on this machine.
#
# Usage: scripts/landing-gate.sh [WORD...]
#
# Always run: the build tool's resolve lines (check-fw-config.sh), the host
# checks with every test but the serial step's (check-host.sh gate), then
# the serial step `cargo test-realtime` on its own. Words add:
#
#   fw       the normal firmware checks (check-fw.sh)
#   fw-full  every firmware variation (check-fw.sh full; instead of fw)
#   web      the web front end (check-web.sh)
#   miri     both Miri lines (check-miri.sh); required when the branch
#            touches what they cover (MIRI_PATHS below): the gate refuses
#            to start without it or skip-miri
#   skip-miri  run no Miri and do not refuse for Miri's paths: only when the
#            user has said to land this branch without Miri (the summary,
#            and so the report, says Miri was skipped)
#   land     once everything has passed, advance `main` to the tested
#            commit (`@-`; the working copy `@` must be empty) while still
#            holding the lock, so the next gate starts from the new main
#   all      fw web miri
#
# Before running anything the gate checks that the branch contains the
# current `main` and has no conflicted commit; after the run, that `main`
# has not moved. At the end (or on a failure) it prints the duration of
# each part and the total: give these to the user in the report. Exit status: 0 passed (and landed with `land`); 1 a check
# failed; 2 usage; 3 the branch is not on the current main (rebase, then
# run again); 75 another landing gate holds the lock (nothing was run).
set -euo pipefail
# Normal priority for the gate and every check it runs (the everyday checks
# run niced; scripts/checks-lib.sh, docs/development.md "Test speed").
export KISEKI_CHECK_NICE=0
source "$(dirname "$0")/checks-lib.sh"
cd "$ROOT"

LOCK="/tmp/kiseki-landing-gate-$(id -u).lock"
INFO="$LOCK.info"
BUSY=75

# Paths whose change requires the Miri lines (AGENTS.md "Checks").
MIRI_PATHS=(fw/kiseki-fw-support crates/kiseki-fw-core crates/kiseki-proto
    crates/kiseki-motion-eval crates/kiseki-link scripts/check-miri.sh)

usage() {
    sed -n '/^# Usage:/,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//' >&2
    exit 2
}

fw="" web=0 miri=0 skip_miri=0 land=0
for arg in "$@"; do
    case "$arg" in
        fw) [ "$fw" = full ] || fw=normal ;;
        fw-full) fw=full ;;
        web) web=1 ;;
        miri) miri=1 ;;
        skip-miri) skip_miri=1 ;;
        land) land=1 ;;
        all) [ "$fw" = full ] || fw=normal; web=1; miri=1 ;;
        -h | --help | help) usage ;;
        *) echo "landing-gate: unknown word '$arg'" >&2; usage ;;
    esac
done
if [ "$miri" = 1 ] && [ "$skip_miri" = 1 ]; then
    echo "landing-gate: 'miri' and 'skip-miri' together" >&2
    exit 2
fi

# --- One gate at a time --------------------------------------------------
# The script re-runs itself under flock(1). -o: the lock's descriptor is not
# passed on, so a process a test leaves behind cannot keep the lock; it is
# released when this script exits or is killed.
if [ -z "${LANDING_GATE_HOLDS_LOCK:-}" ]; then
    command -v flock >/dev/null || { echo "landing-gate: flock(1) not found (util-linux)" >&2; exit 1; }
    true >>"$LOCK" || { echo "landing-gate: cannot create the lock file $LOCK" >&2; exit 1; }
    rc=0
    LANDING_GATE_HOLDS_LOCK=1 flock -n -o -E "$BUSY" "$LOCK" "$0" "$@" || rc=$?
    if [ "$rc" -eq "$BUSY" ]; then
        holder="$(cat "$INFO" 2>/dev/null || echo "unknown")"
        cat >&2 <<EOF

landing-gate: ANOTHER LANDING IS IN PROGRESS. Nothing was run.
  holder: $holder

Only one landing gate runs at a time, because a landing moves main and every
other gate run on the old main is wasted. What to do:
  1. Wait: run \`sleep 30\`, then run this same command again. Repeat until
     it starts (a gate can take several minutes; do not start other heavy
     checks meanwhile).
  2. Before each retry, check whether main moved:
       jj log -r 'main' --no-graph -T 'commit_id.short() ++ " " ++ description.first_line()'
     If it did, rebase first: jj rebase -b <your-bookmark> -d main
     (resolve any conflict) and then retry. The gate also checks this itself
     and stops at once if your branch is not on the current main.
EOF
    fi
    exit "$rc"
fi

# Not passed on: the checks (cargo fw) refuse every KISEKI_FW_* variable.
unset LANDING_GATE_HOLDS_LOCK
started="$(date +%s)"
echo "pid $$, started $(date '+%F %T'), workspace $ROOT, words: ${*:-(none)}" >"$INFO"
trap 'rm -f "$INFO"' EXIT

jjq() { jj --ignore-working-copy log --no-graph "$@"; }

# --- Preflight: the branch is on the current main ------------------------
jj status >/dev/null # snapshot the working copy once
main_start="$(jjq -r main -T commit_id)"
wc_start="$(jjq -r @ -T commit_id)"
if [ -z "$(jjq -r 'main & ::@' -T commit_id)" ]; then
    cat >&2 <<EOF
landing-gate: the working copy does not contain the current main ($(jjq -r main -T 'commit_id.short()')).
Main has moved since you rebased. Rebase (jj rebase -b <your-bookmark> -d main),
resolve any conflict, and run the gate again.
EOF
    exit 3
fi
if [ -n "$(jjq -r '(main..@) & conflicts()' -T 'commit_id ++ "\n"')" ]; then
    echo "landing-gate: the branch has conflicted commits (jj log -r 'main..@'); resolve them first." >&2
    exit 3
fi
if [ -z "$(jjq -r 'main..@ ~ empty()' -T commit_id)" ]; then
    echo "landing-gate: nothing between main and the working copy: nothing to land." >&2
    exit 3
fi
if [ "$land" = 1 ] && [ "$(jjq -r @ -T 'if(empty, "empty")')" != "empty" ]; then
    echo "landing-gate: 'land' needs an empty working copy (the tested commit is @-). Commit first (jj commit)." >&2
    exit 3
fi

changed="$(jj --ignore-working-copy diff --from main --to @ --name-only)"
touches() { grep -qE "^($(IFS='|'; echo "$*"))(/|$)" <<<"$changed"; }
if [ "$miri" = 0 ] && [ "$skip_miri" = 0 ] && touches "${MIRI_PATHS[@]}"; then
    cat >&2 <<EOF
landing-gate: the branch touches what Miri covers (${MIRI_PATHS[*]}).
Add the word 'miri', or 'skip-miri' only if the user said to land without Miri.
EOF
    exit 2
fi
[ -n "$fw" ] || ! touches fw || say "note: the branch touches fw/ and 'fw' was not given; add it if the change touches what fw/ builds"
[ "$web" = 1 ] || ! touches web crates/kiseki-api crates/kiseki-telemetry \
    || say "note: the branch touches web/, kiseki-api or kiseki-telemetry and 'web' was not given"

# The parts' durations (each part also prints its own steps').
PARTS=()
part() {
    local label="$1" t=$SECONDS
    shift
    "$@" || { PARTS+=("$((SECONDS - t))"$'\t'"$label (FAILED)"); return 1; }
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
        if [ "$skip_miri" = 1 ]; then
            printf '  Miri: skipped (skip-miri)\n'
        elif [ "$miri" = 0 ]; then
            printf '  Miri: not run (the branch does not touch what it covers)\n'
        fi
    } >&2
}
failed() {
    gate_summary
    cat >&2 <<EOF

landing-gate: FAILED after $(fmt_secs $(($(date +%s) - started))). main was not moved.
Fix the failure (in the commits it belongs to), then run the gate again.
EOF
}
trap 'rc=$?; [ "$rc" -eq 0 ] || failed; rm -f "$INFO"' EXIT

say "landing gate on $(jjq -r @ -T 'commit_id.short()') (main $(jjq -r main -T 'commit_id.short()')): fw=${fw:-no} web=$web miri=$miri skip-miri=$skip_miri land=$land"

# --- The checks ------------------------------------------------------------
part "check-fw-config" "$ROOT/scripts/check-fw-config.sh"
part "check-host gate (cargo test-gate, doc-tests, clippy, fmt, no_std)" "$ROOT/scripts/check-host.sh" gate
# In a subshell, so that a failing step returns to part() instead of exiting.
realtime() { (SCRIPT_NAME=test-realtime; SCRIPT_START=$SECONDS; step cargo test-realtime); }
part "cargo test-realtime (serial step)" realtime
case "$fw" in
    normal) part "check-fw (normal)" "$ROOT/scripts/check-fw.sh" ;;
    full) part "check-fw full" "$ROOT/scripts/check-fw.sh" full ;;
esac
[ "$web" = 0 ] || part "check-web" "$ROOT/scripts/check-web.sh"
[ "$miri" = 0 ] || part "check-miri" "$ROOT/scripts/check-miri.sh"

# --- Postflight ------------------------------------------------------------
jj status >/dev/null
if [ "$(jjq -r main -T commit_id)" != "$main_start" ]; then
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
say "landing gate PASSED in $(fmt_secs $(($(date +%s) - started))) on $tested"
if [ "$land" = 1 ]; then
    step jj bookmark set main -r "$tested"
    say "landed: main is now $tested. Now delete the bookmark (jj bookmark delete <name>), forget the workspace (jj workspace forget <name>) and remove its directory."
else
    say "not landed (no 'land'). Advance main now, before another gate starts: jj bookmark set main -r $tested"
fi
