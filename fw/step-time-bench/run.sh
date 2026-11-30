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
DIS=$(mktemp)
llvm-objdump -d --no-show-raw-insn "$E" > "$DIS"
sym() { llvm-nm "$E" | awk -v s="$1" '$3 == s { print $1 }'; }
MS=$(sym mark_start)
ME=$(sym mark_end)
DONE=$(sym all_done)
FIFO=$(mktemp -u)
mkfifo "$FIFO"
trap 'rm -f "$FIFO" "$DIS"' EXIT
timeout 600 qemu-system-arm -M microbit -kernel "$E" -nographic -monitor none \
    -serial none -accel tcg,one-insn-per-tb=on -d exec,nochain -D "$FIFO" \
    >/dev/null 2>&1 &
QEMU=$!
python3 - "$MS" "$ME" "$DONE" "$FIFO" "$DIS" <<'PY'
import re, sys
ms, me, done = (int(x, 16) & ~1 for x in sys.argv[1:4])
# Cortex-M0+ cycles per instruction (ARMv6-M, no wait states: the
# firmware runs these from SRAM): loads and stores 2, push/pop and
# ldm/stm 1+N (pop with pc 3+N), taken branch 2, bl 3, bx/blx 2, dmb 3,
# muls 1, everything else 1.
ins = {}
for l in open(sys.argv[5]):
    m = re.match(r'\s*([0-9a-f]+):\s+(\S+)\s*(.*)', l)
    if m:
        ins[int(m.group(1), 16)] = (m.group(2), m.group(3))
def cost(a, nxt):
    op, args = ins.get(a, ("?", ""))
    taken = nxt is not None and nxt not in (a + 2, a + 4)
    if op.startswith(("ldr", "str")):
        return 2
    if op in ("push", "pop", "ldm", "stm", "stmia", "ldmia"):
        n = args.count(",") + 1 if "{" in args else 1
        n = len(re.findall(r"r\d+|lr|pc", args.split("{")[-1]))
        return 1 + n + (2 if "pc" in args else 0)
    if op == "bl":
        return 3
    if op in ("bx", "blx"):
        return 2
    if op == "dmb":
        return 3
    if op == "b" or (op.startswith("b") and len(op) <= 3 and op not in ("bics",)):
        return 2 if taken else 1
    return 1
names = {
    1: "fill: 1 motor x 1 step (same speed)",
    2: "  tick end (no arm owed)",
    3: "fill: 1 motor x 3 steps (speed changed a lot: reseed)",
    4: "  tick end",
    5: "fill: 4 motors x 3 steps (changing a little)",
    6: "  tick end",
}
for base, lvl in ((10, "busy"), (20, "lean"), (30, "full")):
    for k, n in ((1, "kick entry: take the idle motor's entry, one step"),
                 (2, "one isolated step (inside an entry)"),
                 (3, "entry's last step, next entry taken"),
                 (4, "DIR write (reversal)"),
                 (5, "two motors in one write"),
                 (6, "four motors in one write"),
                 (7, "four out of phase: one step")):
        names[base + k] = f"handler [{lvl}]: {n}"
pc = re.compile(r'\[[0-9a-f]+/([0-9a-f]+)/')
state, cur, out = 0, [], []
with open(sys.argv[4]) as f:
    for l in f:
        m = pc.search(l)
        if not m:
            continue
        a = int(m.group(1), 16)
        if a == done:
            break
        if state == 0 and a == ms:
            state, cur = 1, []
            continue
        if state == 1:
            if a == me:
                out.append(cur)
                state = 0
                continue
            cur.append(a)
ids = sorted(names)
import os
if os.environ.get("PROF"):
    want = int(os.environ["PROF"])
    import collections
    sym = {}
    for l in open(sys.argv[5]):
        m = re.match(r'([0-9a-f]+) <(.*)>:', l)
        if m: sym[int(m.group(1),16)] = m.group(2)
    keys = sorted(sym)
    import bisect
    tr = out[ids.index(want)]
    c = collections.Counter()
    for a in tr:
        k = keys[bisect.bisect_right(keys, a) - 1]
        c[sym[k][:110]] += 1
    for k, v in c.most_common():
        print(f"prof {v:6d} {k}")
    if os.environ.get("TRACE"):
        for a in tr:
            k = keys[bisect.bisect_right(keys, a) - 1]
            if os.environ["TRACE"] in sym[k]:
                print("tr", hex(a), *ins.get(a, ("?", "")))
    cc = collections.Counter(tr)
    for a in sorted(cc):
        if cc[a] > 1: print(f"addr {a:08x} {cc[a]} {ins.get(a)}")
print("  instr  cycles")
for i, tr in zip(ids, out):
    cyc = sum(cost(a, tr[j + 1] if j + 1 < len(tr) else None) for j, a in enumerate(tr))
    print(f"{len(tr):7d} {cyc:7d}  {names[i]}")
if len(out) != len(ids):
    print("bench: expected", len(ids), "results, got", len(out)); sys.exit(1)
PY
kill $QEMU 2>/dev/null || true
wait $QEMU 2>/dev/null || true
