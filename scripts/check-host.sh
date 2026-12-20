#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Host workspace checks (AGENTS.md "Checks"), a part of
# scripts/landing-gate.sh: fmt, the test selection's own checks
# (scripts/test-affected-filter.sh), clippy (which also enforces no direct
# clock/sleep/blocking in host code) and the device crates' no_std
# cross-build first, so that they fail fast, then the tests and doc-tests.
#
# Usage: scripts/check-host.sh [lint|tests] [gate] [affected]
#   (none)    everyday: `cargo test-quick` (every test except the slow ones)
#   lint      only the static checks (fmt, the selection's own checks,
#             clippy, the no_std build): under a minute on a warm build.
#             The landing gate runs every part's static checks first
#   tests     only the tests and doc-tests (the static checks already ran)
#   gate      `cargo test-gate` instead (every test but the serial step's);
#             the landing gate runs this, then `cargo test-realtime` on its own
#   affected  the tests limited to those selected by change: the crates the
#             branch changed and their dependents, less the sweeps whose
#             inputs did not change (scripts/affected-filter.sh, which prints
#             what it chose). A diff of documentation only runs no test (and
#             no doc-test) and says so. fmt, clippy and the no_std build
#             always run in full. `gate affected` is what `land` runs
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"
cd "$ROOT"

tests=test-quick
affected=0
lint=1 run_tests=1
for arg in "$@"; do
    case "$arg" in
        lint) run_tests=0 ;;
        tests) lint=0 ;;
        gate) tests=test-gate ;;
        affected) affected=1 ;;
        *) echo "usage: $0 [lint|tests] [gate] [affected]" >&2; exit 2 ;;
    esac
done
[ "$lint$run_tests" != 00 ] || { echo "$0: 'lint' and 'tests' together: give neither for both" >&2; exit 2; }

if [ "$lint" = 1 ]; then
    step cargo fmt --check
    step "$ROOT/scripts/test-affected-filter.sh"
    step cargo clippy --workspace --all-targets -- -D warnings
    step cargo build --release --target thumbv6m-none-eabi --target thumbv7m-none-eabi \
        -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core
fi
if [ "$run_tests" = 0 ]; then
    finish "lint: fmt, clippy, no_std"
    exit 0
fi

if [ "$affected" = 1 ]; then
    filter="$("$ROOT/scripts/affected-filter.sh")"
    if [ "$filter" = none ]; then
        echo "affected: documentation only; no tests selected, so no tests and no doc-tests run" >&2
        finish "$tests (affected: none)"
        exit 0
    elif [ -n "$filter" ]; then
        # A selection with no tests in it passes (with nextest's warning).
        step cargo "$tests" -E "$filter" --no-tests=warn
        tests="$tests (affected: $filter)"
    else
        step cargo "$tests"
        tests="$tests (affected: every test)"
    fi
else
    step cargo "$tests"
fi
step cargo test --workspace --doc
finish "$tests"
