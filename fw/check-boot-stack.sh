#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Regression guard for the boot's stack depth on the STM32F103 (K-615), no
# hardware needed.
#
# Usage: fw/check-boot-stack.sh <ELF> (scripts/check-fw.sh passes the ELF
# of every test config). Only STM32F103 (ARMv7-M) images are checked; an
# image whose ELF attributes name another Cortex-M architecture passes
# with a note (their RAM leaves tens of kilobytes of stack). Everything
# else fails: a missing tool, an ELF without a CPU_arch attribute, a frame
# not found, a call in the walked chain that is indirect, recursive or not
# to a function start, a stack pointer moved by a register.
#
# The F103's deepest stack use at boot is the chain the main task's poll ->
# the boot step (`boot_step`, main.rs) -> `motion::install` -> `store`,
# whose frame holds fw-core's motion context while it is copied into its
# static, and below it the context's constructors (`into_ctx`, the cores'
# `new`, memcpy). An image whose boot copied fw-core's contexts twice (the
# pair `ctx::split` returns, then the side) overflowed its 5 KiB stack at
# boot (K-615). This script takes the main task poll's and the boot step's
# frames by name, and the deepest chain of direct calls (`bl` and tail
# calls) from `motion::install` down, each frame being every push and
# `sub sp` in the whole function; `core::panicking::*` is counted as a leaf
# (a panic does not return). It then checks that the image's own stack
# (`_stack_start - _stack_end`) minus that chain leaves MARGIN bytes.
#
# MARGIN is what the boot must leave for everything this script does not
# walk (fw/README.md "Boot stack", the log-on F103 toolhead, the deepest
# image): main and the executor above the poll (24), the deepest HAL
# interrupt handler (CAN RX, 360) and SysTick with its callees (1 120),
# each with its 36-byte exception frame: 24 + 36 + 360 + 36 + 1 120 =
# 1 576, rounded up to 1 600. SysTick starts only at the end of `install`,
# so counting it over the whole boot is conservative. Raise MARGIN, with
# the reason in the commit message, when the README's analysis shows a
# deeper handler or SysTick; any single frame is `fw/check-stack-frames.sh`'s
# (K-618, run by `cargo build-fw`), not this script's.
set -eu
if [ $# -ne 1 ]; then
    echo "usage: $0 <ELF> (the image to check; scripts/check-fw.sh passes it)" >&2
    exit 2
fi
ELF=$1
MARGIN=1600

fail() {
    echo "check-boot-stack: $*" >&2
    exit 1
}
# The llvm tools: from PATH, else the Rust toolchain's llvm-tools component
# (`rustup component add llvm-tools`), which ships llvm-readobj but no
# llvm-readelf.
tool() {
    if command -v "$1" >/dev/null 2>&1; then
        echo "$1"
        return
    fi
    for t in "$(rustc --print sysroot 2>/dev/null)"/lib/rustlib/*/bin/"$1"; do
        if [ -x "$t" ]; then
            echo "$t"
            return
        fi
    done
    fail "$1 not found on PATH nor in the toolchain (rustup component add llvm-tools)"
}
OBJDUMP=${OBJDUMP:-$(tool llvm-objdump)}
READOBJ=${READOBJ:-$(tool llvm-readobj)}
NM=${NM:-$(tool llvm-nm)}
[ -f "$ELF" ] || fail "$ELF: no such file"

attrs=$("$READOBJ" --arch-specific "$ELF") || fail "$READOBJ --arch-specific $ELF failed"
arch=$(printf '%s\n' "$attrs" | awk '/TagName: CPU_arch$/ { getline; sub(/^ *Description: */, ""); print; exit }')
case $arch in
    "ARM v7") ;;
    "ARM v6-M" | "ARM v6S-M" | "ARM v7E-M" | "ARM v8-M Baseline" | "ARM v8-M Mainline")
        echo "check-boot-stack: $arch image, not an STM32F103 (ARMv7-M), nothing to check"
        exit 0
        ;;
    "") fail "$ELF: no CPU_arch attribute, cannot tell whether it is an STM32F103 image" ;;
    *) fail "$ELF: CPU_arch '$arch' not known to this script" ;;
esac

stack=$("$NM" "$ELF" | awk '
    function hex(s,   i, v) { v = 0; for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
    $3 == "_stack_start" { s = hex($1) } $3 == "_stack_end" { e = hex($1) }
    END { if (s > e && e > 0) print s - e }')
[ -n "$stack" ] || fail "$ELF: _stack_start/_stack_end not found"

dis=$(mktemp)
trap 'rm -f "$dis"' EXIT
"$OBJDUMP" -d -C --no-show-raw-insn "$ELF" >"$dis" || fail "$OBJDUMP -d $ELF failed"

# Frames and direct-call edges of every function; with ROOT set, the
# deepest chain from the functions whose name starts with ROOT (prints the
# depth, then the chain on stderr); with NAME set, the largest frame of the
# functions whose name starts with NAME. Exit 3 on anything unparsed in
# the walked chain.
analyse() {
    awk -v ROOT="${ROOT:-}" -v NAME="${NAME:-}" '
    function num(s,   i, v) {
        if (s !~ /^0x/) return s + 0
        v = 0
        for (i = 3; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1
        return v
    }
    /^[0-9a-f]+ <.*>:$/ {
        cur = $0; sub(/^[0-9a-f]+ </, "", cur); sub(/>:$/, "", cur)
        byaddr[$1] = cur; fr[cur] += 0; next
    }
    cur != "" && /^ *[0-9a-f]+:/ {
        op = $2; args = $0; sub(/^[^\t]*\t[^\t]*\t/, "", args)
        if (op ~ /^push/) {
            regs = args; sub(/^[^{]*\{/, "", regs); sub(/\}.*/, "", regs)
            fr[cur] += 4 * (gsub(/,/, ",", regs) + 1)
        } else if (op ~ /^str/ && args ~ /\[sp, #-[0-9a-fx]+\]!/) {
            v = args; sub(/.*\[sp, #-/, "", v); sub(/\].*/, "", v); fr[cur] += num(v)
        } else if (op ~ /^sub/ && args ~ /^sp, (sp, )?#/) {
            v = args; sub(/.*#/, "", v); fr[cur] += num(v)
        } else if (op ~ /^(sub|add)/ && args ~ /^sp, (sp, )?r/) {
            bad[cur] = bad[cur] " stack pointer moved by a register (" op " " args ");"
        } else if ((op ~ /^blx?$/ && args ~ /^r[0-9]/) || (op == "bx" && args !~ /^lr/)) {
            bad[cur] = bad[cur] " indirect call (" op " " args ");"
        } else if (op == "bl" || (op ~ /^b(eq|ne|cs|cc|hs|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le)?(\.w|\.n)?$/ && args !~ /\+0x[0-9a-f]+> *(@.*)?$/)) {
            # a call, or a branch to the start of a function (a tail call)
            t = args; sub(/^0x/, "", t); sub(/ .*/, "", t)
            while (length(t) < 8) t = "0" t
            edges[cur] = edges[cur] " " t
        }
    }
    function depth(f,   n, i, d, best, c, e) {
        if (f in memo) return memo[f]
        if (onstack[f]) { err = err "\n  recursion at " f; return 0 }
        if (index(f, "core::panicking::") == 1) { memo[f] = fr[f]; return fr[f] }
        if (f in bad) err = err "\n  " f ":" bad[f]
        onstack[f] = 1; best = 0; c = ""
        n = split(edges[f], e, " ")
        for (i = 1; i <= n; i++) {
            if (!(e[i] in byaddr)) { err = err "\n  " f ": branch to 0x" e[i] ", not a function start"; continue }
            if (byaddr[e[i]] == f) continue
            d = depth(byaddr[e[i]])
            if (d > best) { best = d; c = byaddr[e[i]] }
        }
        onstack[f] = 0; memo[f] = fr[f] + best; next_of[f] = c
        return memo[f]
    }
    END {
        best = 0; top = ""
        for (a in byaddr) {
            f = byaddr[a]
            if (NAME != "" && index(f, NAME) == 1 && fr[f] > best) best = fr[f]
            if (ROOT != "" && index(f, ROOT) == 1) { d = depth(f); if (d > best || top == "") { best = d; top = f } }
        }
        for (f = top; f != ""; f = next_of[f]) printf "check-boot-stack:   %5d %s\n", fr[f], substr(f, 1, 110) > "/dev/stderr"
        if (err != "") { print "check-boot-stack: cannot walk the chain:" err > "/dev/stderr"; exit 3 }
        print best + 0
    }' "$dis"
}

poll=$(NAME='<embassy_executor::raw::TaskStorage<kiseki_fw_stm32::____embassy_main_task::' analyse)
step=$(NAME='kiseki_fw_stm32::boot_step::<' analyse)
[ "$poll" -gt 0 ] && [ "$step" -gt 0 ] ||
    fail "a frame was not found (main task poll $poll, boot step $step): renamed or inlined?"
echo "check-boot-stack: deepest chain from motion::install:"
chain=$(ROOT='kiseki_fw_stm32::motion::install' analyse) || fail "the walk from motion::install failed"
# The chain must reach the motion context's copy: `install` -> `store`.
[ "$chain" -gt 0 ] && grep -q '^[0-9a-f]* <kiseki_fw_stm32::motion::store::<' "$dis" ||
    fail "motion::install or motion::store not found: renamed or inlined?"
sum=$((poll + step + chain))
left=$((stack - sum))
echo "check-boot-stack: main task poll $poll + boot step $step + chain from motion::install $chain = $sum bytes; stack $stack, $left left (margin $MARGIN)"
if [ "$left" -lt "$MARGIN" ]; then
    fail "the boot leaves $left bytes of a $stack-byte stack, under the $MARGIN the interrupts need: a large value copied on the stack again, or .bss grown? (fw/README.md \"Boot stack\", K-615)"
fi
