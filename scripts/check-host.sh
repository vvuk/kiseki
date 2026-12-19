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
# Usage: scripts/check-host.sh [gate] [affected]
#   (none)    everyday: `cargo test-quick` (every test except the slow ones)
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
for arg in "$@"; do
    case "$arg" in
        gate) tests=test-gate ;;
        affected) affected=1 ;;
        *) echo "usage: $0 [gate] [affected]" >&2; exit 2 ;;
    esac
done

step cargo fmt --check
step "$ROOT/scripts/test-affected-filter.sh"
step cargo clippy --workspace --all-targets -- -D warnings
step cargo build --release --target thumbv6m-none-eabi --target thumbv7m-none-eabi \
    -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core

if [ "$affected" = 1 ]; then
    filter="$("$ROOT/scripts/affected-filter.sh")"
    if [ "$filter" = none ]; then
        echo "affected: documentation only; no tests selected, so no tests and no doc-tests run (fmt, clippy and the no_std build did)" >&2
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
