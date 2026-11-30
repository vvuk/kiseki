#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Instruction counts of the timed step fill and handler (kiseki_fw_support::step_interval)
# on QEMU's Cortex-M0 model (-M microbit): builds the bench for thumbv6m as
# the firmware's release profile, runs it with one instruction per
# translation block and the exec trace, and counts the instructions between
# each mark_start(id) and the following mark_end(). Instructions, not
# cycles (no flash wait states, no bus timing). Needs qemu-system-arm,
# llvm-nm, python3. Usage: fw/step-time-bench/run.sh
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR=../target/step-time-bench
cargo build -q --release
E=$CARGO_TARGET_DIR/thumbv6m-none-eabi/release/step-time-bench
sym() { llvm-nm "$E" | awk -v s="$1" '$3 == s { print $1 }'; }
MS=$(sym mark_start)
ME=$(sym mark_end)
DONE=$(sym all_done)
FIFO=$(mktemp -u)
mkfifo "$FIFO"
trap 'rm -f "$FIFO"' EXIT
timeout 600 qemu-system-arm -M microbit -kernel "$E" -nographic -monitor none \
    -serial none -accel tcg,one-insn-per-tb=on -d exec,nochain -D "$FIFO" \
    >/dev/null 2>&1 &
QEMU=$!
python3 - "$MS" "$ME" "$DONE" "$FIFO" "${PROFILE:-0}" <<'PY'
import re, sys, collections
ms, me, done = (int(x, 16) & ~1 for x in sys.argv[1:4])
# PROFILE=<n>: also print the executed count per address of the n-th
# measured scenario (1-based, in run order), for `llvm-objdump -d`.
prof = int(sys.argv[5]); hist = collections.Counter()
names = {
    1: "fill: 1 motor x 1 step (same speed as the last sample)",
    2: "fill: 1 motor x 3 steps (same speed)",
    3: "fill: 1 motor x 3 steps (speed changed a little: kept/Newton)",
    4: "fill: 1 motor x 3 steps (speed changed a lot: reseed)",
    5: "fill: 4 motors x 3 steps (changing a little)",
    10: "handler, 1 motor: pend run (take entry, arm DIR)",
    11: "handler, 1 motor: one step at its instant, next armed",
    12: "handler, 1 motor: a tick late, back to back to the cap",
    20: "handler, 4 motors out of phase: pend run (4 entries taken)",
    21: "handler, 4 motors out of phase: one step, next armed",
    22: "handler, 4 motors out of phase: a tick late, to the cap",
    30: "handler, 4 motors in phase: pend run",
    31: "handler, 4 motors in phase: one write for 4 steps, next armed",
    32: "handler, 4 motors in phase: a tick late, to the cap",
}
pc = re.compile(r'\[[0-9a-f]+/([0-9a-f]+)/')
state, n, cur, out = 0, 0, None, []
prev_a = None
with open(sys.argv[4]) as f:
    for l in f:
        m = pc.search(l)
        if not m:
            continue
        a = int(m.group(1), 16)
        if a == done:
            break
        if state == 0 and a == ms:
            state, n, cur = 1, 0, None
            continue
        if state == 1:
            if cur is None:
                cur = 0  # id is read from r0 in the caller: count from here
            if a == me:
                out.append(n)
                state = 0
                continue
            n += 1
            if len(out) + 1 == prof:
                hist[a] += 1
for a, c in sorted(hist.items()):
    print(f"prof {a:08x} {c}")
ids = [1,2,3,4,5,10,11,12,20,21,22,30,31,32]
for i, c in zip(ids, out):
    print(f"{c:7d}  {names[i]}")
if len(out) != len(ids):
    print("bench: expected", len(ids), "results, got", len(out)); sys.exit(1)
PY
kill $QEMU 2>/dev/null || true
wait $QEMU 2>/dev/null || true
