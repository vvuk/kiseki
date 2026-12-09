#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Host workspace checks (AGENTS.md "Checks"): tests, doc-tests, clippy
# (which also enforces no direct clock/sleep/blocking in host code), fmt,
# and the device crates' no_std cross-build.
#
# Usage: scripts/check-host.sh [gate]
#   (none)  everyday: `cargo test-quick` (every test except the slow ones)
#   gate    `cargo test-gate` instead (every test but the serial step's);
#           the landing gate runs this, then `cargo test-realtime` on its own
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"
cd "$ROOT"

tests=test-quick
for arg in "$@"; do
    case "$arg" in
        gate) tests=test-gate ;;
        *) echo "usage: $0 [gate]" >&2; exit 2 ;;
    esac
done

step cargo "$tests"
step cargo test --workspace --doc
step cargo clippy --workspace --all-targets
step cargo fmt --check
step cargo build --release --target thumbv6m-none-eabi --target thumbv7m-none-eabi \
    -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core
finish "$tests"
