#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Miri (landing gate only; nightly toolchain, `rustup +nightly component add
# miri`), for the host-testable modules that contain or directly support
# `unsafe` code. Add each new such module to the filters below.
#
# Needed only when the branch's diff against `main` touches what they cover:
# MIRI_PATHS in scripts/landing_gate.py (`fw/kiseki-fw-support`, `kiseki-fw-core`, the crates
# those build on, or this script). The gate warns when they
# are touched and `miri` was not asked for.
#
# The fw-support line keeps its own target directory outside the repo
# (`~/.cache/kiseki-miri`, the one cache AGENTS.md allows).
#
# Usage: scripts/check-miri.sh [fw-support|host]
#   fw-support  the firmware workspace's line only
#   host        the lines of the host workspace's crates only
#   Without a word both run. The gate runs the two side by side.
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"

case "${1:-}" in
    "" | fw-support | host) ;;
    *) echo "usage: $0 [fw-support|host]" >&2; exit 2 ;;
esac

if [ "${1:-fw-support}" = fw-support ]; then
    cd "$ROOT/fw"
    step env CARGO_TARGET_DIR="$HOME/.cache/kiseki-miri" cargo +nightly miri test \
        -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu -- log_ring spsc irq_cell dual_core mailbox step_event_ring::tests::ring_ uart_rx
fi
if [ "${1:-host}" = host ]; then
    cd "$ROOT"
    step cargo +nightly miri test -p kiseki-fw-core -- ctx_ tests_schedule
    # The two sides of the stage ABI against each other; `dlopen` itself is out of
    # Miri's reach (crates/kiseki-stage/tests/load.rs).
    step cargo +nightly miri test -p kiseki-stage --lib --features load -- table_
fi
finish "${1:-}"
