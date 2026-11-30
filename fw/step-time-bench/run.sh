#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Instruction counts of the timed step fill (kiseki_fw_support::step_time)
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
    1: "fill+seal, no motor steps (4 motors idle)",
    2: "fill+seal, 1 motor x 1 step",
    3: "fill+seal, 2 motors x 1 step",
    4: "fill+seal, 3 motors x 1 step",
    5: "fill+seal, 4 motors x 1 step",
    6: "fill+seal, 1 motor x 2 steps",
    7: "fill+seal, 1 motor x 4 steps",
    8: "fill+seal, 1 motor x 8 steps",
    9: "fill+seal, typical: 3 motors x 2 steps",
    10: "fill+seal, typical, accelerating",
    11: "fill+seal, 4 x 10 steps (over budget 30)",
    12: "fill+seal, 4 x 20 steps (over budget)",
    13: "fill+seal, 4 x 30 steps (over budget)",
    14: "fill+seal, 4 x 10 steps, no budget",
    15: "fill+seal, 4 x 4 steps (budget 3)",
    16: "fill+seal, 4 x 10 steps (budget 3)",
    17: "fill+seal, 4 x 12 steps (budget 10)",
    18: "fill+seal, 1 x 12 steps (budget 10)",
    20: "player: begin + 1 event + end",
    21: "player: begin + 16 events + end",
    30: "event handler: one event at its instant, next armed (4/frame)",
    31: "event handler: late, 3 events back to back + frame end + next armed",
    32: "event handler: one event at its instant, next armed (17/frame)",
    33: "event handler: late, 16 events back to back + frame end + next armed",
    34: "event handler: 3 idle frames passed + frame begun + event armed",
    35: "event handler: next frame not sealed (waiting)",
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
ids = [1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,20,21,30,31,32,33,34,35]
for i, c in zip(ids, out):
    print(f"{c:7d}  {names[i]}")
if len(out) != len(ids):
    print("bench: expected", len(ids), "results, got", len(out)); sys.exit(1)
PY
kill $QEMU 2>/dev/null || true
wait $QEMU 2>/dev/null || true
