# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Helpers sourced by the scripts/check-*.sh scripts and landing-gate.sh.
# Every step runs under `timeout 600` (AGENTS.md: a timeout is a failure to
# diagnose, never retried). The first failing step stops the script.
#
# Every step prints its duration; `finish NAME` (and a failure) prints the
# steps that took LONG_STEP seconds or more and the script's total, for the
# report to the user.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# The everyday checks run niced (docs/development.md "Test speed"): with
# several agents building at once, a landing, which runs at normal
# priority, gets the CPU first. A check script re-executes itself once under
# `nice -n $KISEKI_CHECK_NICE` (default 10); the environment marks it so
# nested check scripts do not nice again. The gate (landing_gate.py) sets
# the priority of its parts itself and marks the environment the same way.
_nice="${KISEKI_CHECK_NICE:-10}"
case "$_nice" in
    0) ;;
    [1-9] | 1[0-9]) # nice -n 1..19
        if [ -z "${KISEKI_CHECK_NICED:-}" ]; then
            if command -v nice >/dev/null 2>&1; then
                export KISEKI_CHECK_NICED=1
                exec nice -n "$_nice" "$BASH" "$0" "$@"
            fi
            echo "warning: nice not found; running at normal priority" >&2
        fi
        ;;
    *)
        echo "KISEKI_CHECK_NICE must be an integer from 0 (no nice) to 19, not '$_nice'" >&2
        exit 2
        ;;
esac
STEP_TIMEOUT=600
LONG_STEP=10
SCRIPT_NAME="$(basename "$0" .sh)"
SCRIPT_START=$SECONDS
STEP_TIMES=()

say() { printf '\n==> %s\n' "$*" >&2; }

# Durations as "1m 05s" or "42 s".
fmt_secs() {
    if [ "$1" -ge 60 ]; then printf '%dm %02ds' $(($1 / 60)) $(($1 % 60)); else printf '%d s' "$1"; fi
}

# timing_summary: the long steps and the total so far, on stderr.
timing_summary() {
    local line
    {
        printf '\n%s durations (steps of %d s or more):\n' "$SCRIPT_NAME" "$LONG_STEP"
        for line in "${STEP_TIMES[@]}"; do
            [ "${line%%$'\t'*}" -lt "$LONG_STEP" ] || printf '  %10s  %s\n' "$(fmt_secs "${line%%$'\t'*}")" "${line#*$'\t'}"
        done
        printf '  %10s  total\n' "$(fmt_secs $((SECONDS - SCRIPT_START)))"
    } >&2
}

# Record a step's duration (seconds since $1) under the label $2.
record() {
    local d=$((SECONDS - $1))
    STEP_TIMES+=("$d"$'\t'"$2")
    printf '    (%s)\n' "$(fmt_secs "$d")" >&2
}

fail() {
    printf '\nFAILED: %s\n' "$*" >&2
    timing_summary
    exit 1
}

# finish: the closing line and the durations.
finish() {
    say "$SCRIPT_NAME: all passed${1:+ ($1)}"
    timing_summary
}

# step CMD...: run CMD; fail if it fails.
step() {
    local t=$SECONDS rc=0
    say "$*"
    timeout "$STEP_TIMEOUT" "$@" || rc=$?
    record "$t" "$*"
    [ "$rc" -eq 0 ] || fail "$* (exit $rc)"
}

# build_ks_fw: builds the program behind `cargo fw` once; "$KS_FW" (from the
# repository root) then runs it without a `cargo run`, which costs more than
# the program itself. A copy: another cargo command of the same gate run may
# replace the original at any moment. Not in target/ itself: with fw/ and
# configs/ one directory up the program takes itself for the one of a release
# package, and builds in the user's data directory.
KS_FW=target/debug/ks-fw-for-checks
build_ks_fw() {
    step cargo build -q -p kiseki-fwbuild
    cp --remove-destination "$ROOT/target/debug/ks-fw" "$ROOT/$KS_FW"
}

# expect_out PATTERN CMD...: CMD succeeds and its standard output contains
# PATTERN (a fixed string).
expect_out() {
    local pat="$1" out rc=0 t=$SECONDS
    shift
    say "$* | grep -q '$pat'"
    out="$(timeout "$STEP_TIMEOUT" "$@")" || rc=$?
    record "$t" "$*"
    [ "$rc" -eq 0 ] || { printf '%s\n' "$out" >&2; fail "$* (exit $rc)"; }
    grep -qF -- "$pat" <<<"$out" || { printf '%s\n' "$out" >&2; fail "output of '$*' lacks '$pat'"; }
}

# expect_no_out PATTERN CMD...: CMD succeeds and its standard output lacks
# PATTERN.
expect_no_out() {
    local pat="$1" out rc=0 t=$SECONDS
    shift
    say "$* | ! grep -q '$pat'"
    out="$(timeout "$STEP_TIMEOUT" "$@")" || rc=$?
    record "$t" "$*"
    [ "$rc" -eq 0 ] || { printf '%s\n' "$out" >&2; fail "$* (exit $rc)"; }
    if grep -qF -- "$pat" <<<"$out"; then
        printf '%s\n' "$out" >&2
        fail "output of '$*' contains '$pat'"
    fi
}

# expect_refusal PATTERN CMD...: CMD fails and its output (stdout and stderr)
# contains PATTERN.
expect_refusal() {
    local pat="$1" out t=$SECONDS
    shift
    say "$* (expected to fail with '$pat')"
    if out="$(timeout "$STEP_TIMEOUT" "$@" 2>&1)"; then
        record "$t" "$*"
        printf '%s\n' "$out" >&2
        fail "'$*' succeeded; a refusal was expected"
    fi
    record "$t" "$*"
    grep -qF -- "$pat" <<<"$out" || { printf '%s\n' "$out" >&2; fail "refusal of '$*' lacks '$pat'"; }
}
