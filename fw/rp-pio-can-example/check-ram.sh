#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0

# Checks that everything the CAN interrupt handler of a linked image calls is
# in RAM: `rp-pio-can.x` places it by name, and a name can change. A call by
# pointer is not followed; the only ones are the wakers of the tasks.
#
# Usage: check-ram.sh <llvm-objdump> <elf>
set -eu
[ $# -eq 2 ] || { echo "usage: $0 <llvm-objdump> <elf>" >&2; exit 2; }
"$1" -d --no-show-raw-insn "$2" | awk '
    /^[0-9a-f]+ <.*>:$/ {
        at = $1; name[at] = $2; order[++n] = at
        if ($2 ~ /^<PIO[01]_IRQ_1>:$/) root[at] = 1
        next
    }
    n && match($0, /^[0-9a-f]+:/) { last[at] = substr($0, 1, RLENGTH - 1) }
    # A branch: "bl 0x20001234 <symbol+0x..>". The padding between functions
    # can look like one, to a place that is in none.
    n && match($0, /[ \t]b[a-z.]*[ \t]+0x[0-9a-f]+/) {
        to = substr($0, RSTART, RLENGTH); sub(/.*0x/, "", to)
        while (length(to) < 8) to = "0" to
        calls[at] = calls[at] " " to
    }
    # The function an address is in. All have 8 digits: text order.
    function of(a,   lo, hi, mid) {
        lo = 1; hi = n
        while (lo < hi) {
            mid = int((lo + hi + 1) / 2)
            if (order[mid] "" <= a "") lo = mid; else hi = mid - 1
        }
        return a "" <= last[order[lo]] "" ? order[lo] : ""
    }
    function visit(f,   i, k, c) {
        if (f == "" || f in seen) return
        seen[f] = 1; count++
        # A thunk is how code in RAM reaches flash.
        if (f !~ /^2/ || name[f] ~ /Thunk/) {
            print "check-ram: the CAN interrupt runs " name[f] " at 0x" f ", not in RAM" > "/dev/stderr"
            bad = 1
        }
        k = split(calls[f], c, " ")
        for (i = 1; i <= k; i++) visit(of(c[i]))
    }
    END {
        for (r in root) visit(r)
        if (count < 5) { print "check-ram: no CAN interrupt handler found" > "/dev/stderr"; exit 1 }
        if (!bad) print "check-ram: " count " functions, all in RAM"
        exit bad
    }
'
