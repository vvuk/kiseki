#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# RAM placement guard for the STM32H7 images (K-665), no hardware needed.
#
# Usage: fw/check-h7-ram.sh <ELF> (scripts/check-fw.sh passes the ELF of
# every test config). Only ARMv7E-M images with the H7 layout (the H723,
# H743 and H750) are checked; ARMv6-M (G0), ARMv7-M (F103) and STM32F4
# (ARMv7E-M without that layout) images pass with a note.
#
# Why. The H7 images link the stack and four motion statics in the DTCM
# (0x2000_0000), which DMA1, DMA2 and the USB OTG cores cannot reach
# (RM0433 Rev 9 Table 3 p. 104, RM0468 Rev 3 Table 2 p. 106), and
# everything else in the AXI SRAM (0x2400_0000). `memory.x` places them by
# symbol name and its ASSERTs check that the four are there (build.rs);
# this script checks the linked image from the outside:
#  * `_stack_end` is 0x2000_0000 and `_stack_start` is the start of the
#    DTCM statics, below 0x2001_FFF0 (the H750's second Katapult slot);
#  * every data symbol in the DTCM is one of the four statics
#    (`motion::MOTION`, `MOTION_CTX`, `SHARED`, `M_CORE`), in a precise-ring image
#    also its three (`precise_ring::RING`, `PLAYER`, `PLAY_STATS`: in an
#    image that has them, all three there; K-774), or a linker symbol of the layout: no other
#    static, so no DMA buffer, the task pool or the Katapult slot, can
#    have moved there;
#  * every other data symbol is in the 128 KiB AXI SRAM region.
#  * the image contains no VFP/FP instruction (see "FP" below);
# What it cannot see: a DMA buffer inside one of the four statics (a
# field of the board half, say). Those must stay CPU-only (fw/README.md
# "H7 memory", the audit).
#
# FP. The H7 target is hard-float and cortex-m-rt enables the FPU, with
# lazy FP stacking on (FPCCR.LSPEN = 1). If thread code ever ran an FP
# instruction, an exception entered after a stack overflow would reserve
# its (lazy) FP frame below 0x2000_0000, and the first FP instruction of
# the Rust HardFault handler would then write that frame, bus-fault at
# priority -1 and lock the core up (review of K-665, finding 1). The
# HardFault entry (`fw/kiseki-fw-stm32/src/panic.rs`, `hard_fault_vector`)
# does not handle lazy FP state. So no H7 image may contain FP code until
# that is fixed there (clear FPCCR.LSPACT in the entry before the `bx`, or
# set FPCCR.LSPEN = 0 at boot; K-681). To allow FP code later, fix the
# entry first, then remove this check.
set -eu
if [ $# -ne 1 ]; then
    echo "usage: $0 <ELF> (the image to check; scripts/check-fw.sh passes it)" >&2
    exit 2
fi
ELF=$1

fail() {
    echo "check-h7-ram: $*" >&2
    exit 1
}
. "$(dirname "$0")/llvm-tools.sh"
READOBJ=${READOBJ:-$(llvm_tool llvm-readobj)} || exit 1
NM=${NM:-$(llvm_tool llvm-nm)} || exit 1
OBJDUMP=${OBJDUMP:-$(llvm_tool llvm-objdump)} || exit 1
[ -f "$ELF" ] || fail "$ELF: no such file"

attrs=$("$READOBJ" --arch-specific "$ELF") || fail "$READOBJ --arch-specific $ELF failed"
arch=$(printf '%s\n' "$attrs" | awk '/TagName: CPU_arch$/ { getline; sub(/^ *Description: */, ""); print; exit }')
case $arch in
    "ARM v7E-M") ;;
    "ARM v6-M" | "ARM v6S-M" | "ARM v7")
        echo "check-h7-ram: $arch image, not an STM32H7 (ARMv7E-M), nothing to check"
        exit 0
        ;;
    "") fail "$ELF: no CPU_arch attribute, cannot tell whether it is an STM32H7 image" ;;
    *) fail "$ELF: CPU_arch '$arch' not known to this script" ;;
esac

# The STM32F4 is ARMv7E-M too. An H7 image always has the DTCM layout's
# symbols and its statics in the AXI SRAM (0x2400_0000..); an F4 image has
# neither (its RAM is at 0x2000_0000, kiseki_fw_support::chip::ram).
h7syms=$("$NM" "$ELF") || fail "$NM $ELF failed"
if ! printf '%s\n' "$h7syms" | grep -q ' __kiseki_dtcm_start$' &&
    ! printf '%s\n' "$h7syms" | grep -qiE '^2401?[0-9a-f]{4} [bBdD] '; then
    echo "check-h7-ram: ARMv7E-M image without the H7 layout (no DTCM region, no static in the AXI SRAM): an STM32F4 image, nothing to check"
    exit 0
fi

# Any FP instruction: a VFP mnemonic (v...: vldr, vadd.f32, vmov, vpush,
# vmrs, ...). Disassembly lines are "addr: bytes mnemonic operands"; the
# condition code "vs" appears only as a suffix, never as a mnemonic start.
fp=$("$OBJDUMP" -d --no-show-raw-insn "$ELF" 2>/dev/null |
    awk '/^ *[0-9a-f]+:[ \t]+v[a-z0-9.]*([ \t]|$)/ { n++; if (n <= 3) ex = ex "\n  " $0 } END { if (n) printf "%d%s", n, ex }') || fail "$OBJDUMP $ELF failed"
if [ -n "$fp" ]; then
    n=${fp%%
*}
    fail "$ELF: $n VFP/FP instruction(s) in an STM32H7 image (first ones:${fp#"$n"}). The HardFault entry does not handle lazy FP stacking: after a stack overflow the FP frame would lie below the DTCM and the handler's first FP instruction would lock the core up before the outputs are safe. Fix hard_fault_vector in fw/kiseki-fw-stm32/src/panic.rs first (K-681), then drop this check"
fi

syms=$("$NM" -C "$ELF") || fail "$NM $ELF failed"
printf '%s\n' "$syms" | awk '
    function hex(s,   i, v) { v = 0; s = tolower(s); for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
    BEGIN {
        DTCM = hex("20000000"); DTCM_END = hex("2001fff0")
        AXI = hex("24000000"); AXI_END = hex("24020000")
        allowed["kiseki_fw_stm32::motion::MOTION"] = 1
        allowed["kiseki_fw_stm32::motion::MOTION_CTX"] = 1
        allowed["kiseki_fw_stm32::motion::SHARED"] = 1
        allowed["kiseki_fw_stm32::motion::M_CORE"] = 1
        ring["kiseki_fw_stm32::precise_ring::RING"] = 1
        ring["kiseki_fw_stm32::precise_ring::PLAYER"] = 1
        ring["kiseki_fw_stm32::precise_ring::PLAY_STATS"] = 1
        bad = 0; n = 0; nr = 0
    }
    # Address, type, name (the name may contain spaces once demangled).
    NF >= 3 {
        a = hex($1); t = $2; name = $3
        for (i = 4; i <= NF; i++) name = name " " $i
        # A static LLVM split by field keeps its name with " (.N)".
        sub(/ \(\.[0-9]+\)$/, "", name)
        if (name == "_stack_end") se = a
        if (name == "_stack_start") ss = a
        if (name == "__kiseki_dtcm_statics") st = a
        if (t !~ /^[bBdD]$/) next
        # The layout'"'"'s own linker symbols (zero-sized markers, some at the
        # region'"'"'s end).
        if (name ~ /^(_stack_(start|end)|__kiseki_dtcm_[a-z_]+)$/) next
        if (name in ring) anyring = 1
        if (a >= DTCM && a < DTCM_END) {
            if (name in allowed) { n++; next }
            if (name in ring) { if (!(name in seen)) nr++; seen[name] = 1; next }
            printf "check-h7-ram: %s at %s in the DTCM: only the motion statics may be there\n", name, $1 > "/dev/stderr"
            bad = 1
        } else if (a < AXI || a > AXI_END) {
            # (`> AXI_END`: a zero-sized end marker may sit at the end.)
            printf "check-h7-ram: %s at %s outside the AXI SRAM region\n", name, $1 > "/dev/stderr"
            bad = 1
        }
    }
    END {
        if (se != DTCM) { print "check-h7-ram: _stack_end not at 0x20000000" > "/dev/stderr"; bad = 1 }
        if (st == 0 || ss != st || ss <= se || ss > DTCM_END) { print "check-h7-ram: _stack_start not at the start of the DTCM statics, inside the DTCM" > "/dev/stderr"; bad = 1 }
        if (n != 4) { printf "check-h7-ram: %d of the 4 motion statics in the DTCM\n", n > "/dev/stderr"; bad = 1 }
        if ((anyring || nr != 0) && nr != 3) { printf "check-h7-ram: %d of the 3 precise-ring statics in the DTCM\n", nr > "/dev/stderr"; bad = 1 }
        if (bad) exit 1
        printf "check-h7-ram: stack 0x%08x..0x%08x (%d bytes) and the 4 motion statics%s in the DTCM, every other static in the AXI SRAM\n", se, ss, ss - se, (nr ? " and the 3 precise-ring statics" : "")
    }
' || fail "$ELF: RAM placement wrong (fw/README.md \"H7 memory\")"
