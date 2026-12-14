#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Host workspace checks (AGENTS.md "Checks"): tests, doc-tests, clippy
# (which also enforces no direct clock/sleep/blocking in host code), fmt,
# and the device crates' no_std cross-build.
#
# Usage: scripts/check-host.sh [gate | affected]
#   (none)    everyday: `cargo test-quick` (every test except the slow ones)
#   gate      `cargo test-gate` instead (every test but the serial step's);
#             the landing gate runs this, then `cargo test-realtime` on its own
#   affected  opt-in, for iterating: `cargo test-quick` limited to the crates
#             the branch changed and their dependents
#             (scripts/affected-filter.sh, which prints what it chose). A diff
#             of documentation only runs no test (and no doc-test) and says so;
#             clippy, fmt and the no_std build still run. The check before
#             review stays the full everyday run
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"
cd "$ROOT"

tests=test-quick
affected=0
skip_tests=0
for arg in "$@"; do
    case "$arg" in
        gate) tests=test-gate ;;
        affected) affected=1 ;;
        *) echo "usage: $0 [gate | affected]" >&2; exit 2 ;;
    esac
done
if [ "$affected" = 1 ] && [ "$tests" = test-gate ]; then
    echo "usage: $0 [gate | affected]: not both" >&2
    exit 2
fi

if [ "$affected" = 1 ]; then
    filter="$("$ROOT/scripts/affected-filter.sh")"
    if [ "$filter" = none ]; then
        echo "affected: documentation only; no tests selected, so no tests and no doc-tests run (clippy, fmt and the no_std build still do)" >&2
        tests="$tests (affected: none)"
        skip_tests=1
    elif [ -n "$filter" ]; then
        step cargo "$tests" -E "$filter"
        tests="$tests (affected: $filter)"
    else
        step cargo "$tests"
        tests="$tests (affected: every test)"
    fi
else
    step cargo "$tests"
fi
if [ "$skip_tests" = 0 ]; then
    step cargo test --workspace --doc
fi
step cargo clippy --workspace --all-targets -- -D warnings
step cargo fmt --check
step cargo build --release --target thumbv6m-none-eabi --target thumbv7m-none-eabi \
    -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core
finish "$tests"
