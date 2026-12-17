#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Stack frame guard for the images with the stack below the statics
# (K-618: the STM32F103), no hardware needed.
#
# Usage: fw/check-stack-frames.sh [--quiet] <ELF>. --quiet (`ks-fw` from
# a release package): a pass prints nothing, a failure everything on
# stderr, same exit status.
# `cargo fw` runs it on every image it links whose chip has that layout (`kiseki-fwbuild`, `run.rs`;
# so scripts/check-fw.sh, which builds through it, and every `--flash`
# get it too), and fails the build when it fails. Exit 0 pass, 1 a frame
# over budget or not parsed, 2 not such an image or no code seen, 3 an
# LLVM tool missing (`rustup component add llvm-tools`).
#
# Why. In those images the stack starts at the bottom of the SRAM
# (0x2000_0000: `.kiseki_stack`, or on an F103xE behind Katapult the
# stack below the Katapult slot, build.rs) and an overflow is caught only
# because its first write below the SRAM faults. Below the SRAM of every
# STM32F103 here lie
# 0x1FFF_F810..0x1FFF_FFFF, reserved (2032 bytes), then the option bytes
# (0x1FFF_F800..0x1FFF_F80F) and the system memory (0x1FFF_F000..
# 0x1FFF_F7FF, the ROM bootloader) (RM0008 Rev 21, section 3.3, p. 50, and
# Table 5, p. 55; DS5319 Rev 20, Figure 11, p. 34, the x8/xB; DS5792 Rev
# 13, Figure 9, p. 40, the xC/xD/xE). What a data write to
# the reserved range does is not stated by ST (hwtest 363, K-619, measures
# it); what a write to the option bytes or the system memory does is not
# stated either, and if it is ignored the function runs on with ROM bytes
# for locals. So the first write below the SRAM must land in the reserved
# 2032 bytes, and that is guaranteed only when no stretch of stack below
# the last write can be longer than that. The ways SP moves past memory not
# yet written:
#  * a frame's adjustment (`sub sp`): the frame below the pushes is written
#    by the function's own stores, in any order;
#  * a push writes at once, within 56 bytes of the SP before it;
#  * a call writes nothing, so a callee runs on from the caller's frame:
#    its push writes within 56 bytes of that; a leaf that adjusts SP
#    without a push (no write at its top) adds its whole frame;
#  * an exception's stacking writes within 36 bytes of SP (32-byte frame,
#    4 bytes of alignment; no FPU on the M3).
# Hence two budgets: every frame (pushes plus adjustments) at most
# FRAME_MAX = 1536 bytes, and a frame with an adjustment not preceded by a
# push (a leaf whose top is unwritten, or code after the function's
# epilogue that adjusts SP again) at most LEAF_MAX = 448 bytes: 1536 +
# 448 + 36 = 2020 <= 2032, and 1536 + 56 for a callee's push.
#
# How. Functions are the symbol table's sized code symbols (`llvm-nm -S`;
# one nested in another is ignored, so a symbol inside a function does
# not split its frame); code outside every sized symbol is checked as a
# unit of its own, per gap. Each unit's instructions are scanned:
#  * pushes: `push`, `stmdb sp!`, `str`/`strd` with `[sp, #-n]!`;
#  * adjustments: `sub sp, #imm` (and `sub.w`, `subw`), and `sub sp, rN`
#    where rN was set by the instructions right before it: `movw` (+
#    `movt`), `mov`/`movs` with an immediate, or `ldr` from a literal word
#    of the image. Any other instruction forgets every known constant (fail
#    closed: a call, a second destination, a bit-field insert may write
#    the register), so a register whose value is not known there makes
#    the frame unparsed;
#  * releases (tracked for the leaf rule): `pop`, `ldm sp!`, `ldr rN,
#    [sp], #n`, `add sp` with an immediate or a known non-negative
#    constant;
#  * any other instruction that writes SP (`mov sp, rN`, `msr msp`, `add
#    sp, rN` with rN unknown, ...) is unparsed, except in the functions
#    that set SP rather than grow a frame: `Reset` (cortex-m-rt's, `msr
#    msp`) and `HardFault` (K-618's entry, `panic.rs`: SP to
#    `_stack_start`).
# An unparsed SP write fails the check. A unit's frame is the sum of all
# its pushes and adjustments (several prologues on different paths are
# added: conservative). It is "adjustment first" when some adjustment
# comes while the pushes and adjustments before it are all released (the
# straight-line count back at zero): then LEAF_MAX applies to the whole
# frame. Calls are not followed: this bounds frames, not the depth of a
# chain (K-97). A disassembly without code, or without the `Reset` and
# `HardFault` symbols, is refused (exit 2) rather than passed.
#
# Exempt by construction: the large-frame function of the
# `stack-overflow-large-test` feature (`status.rs`), whose ~3 KiB frame is
# the hardware test of this very limit (hwtest 363 step 6). It exists only
# in an image built with that feature (a hardware-test image: features
# enter the build hash, so a printer config refuses it); in every other
# image the name matches nothing. Matched by the exact symbol name.
#
# Changing a budget: only with the arithmetic above (and the reserved
# range of the part, if another chip gets this layout).
set -eu
if [ $# -eq 2 ] && [ "$1" = --quiet ]; then
    rc=0
    out=$(sh "$0" "$2" 2>&1) || rc=$?
    # `|| :`: a closed stderr must not replace the exit status.
    [ "$rc" -eq 0 ] || printf '%s\n' "$out" >&2 || :
    exit "$rc"
fi
if [ $# -ne 1 ] || [ "$1" = --quiet ]; then
    echo "usage: $0 [--quiet] <ELF> (an image with the stack below the statics; cargo fw build runs it)" >&2
    exit 2
fi
ELF=$1
. "$(dirname "$0")/llvm-tools.sh"
OBJDUMP=${OBJDUMP:-$(llvm_tool llvm-objdump)} || exit 3
READOBJ=${READOBJ:-$(llvm_tool llvm-readobj)} || exit 3
NM=${NM:-$(llvm_tool llvm-nm)} || exit 3
FRAME_MAX=1536
LEAF_MAX=448
SP_SETTERS='Reset HardFault'
EXEMPT='kiseki_fw_stm32::status::stack_overflow_test_large'

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# Captured, not piped into `grep -q` (an early exit of grep must not make
# the test fail open).
"$READOBJ" --sections "$ELF" >"$tmp/sections"
"$NM" -C -S --defined-only "$ELF" >"$tmp/nm.raw"
# The layout, identified exactly (build.rs): the stack's lowest address
# (`_stack_end`) is the start of the SRAM, and either the stack is the
# `.kiseki_stack` section, or (the split layout behind Katapult) the
# stack's top (`_stack_start`) is the Katapult slot, `.kiseki_bootreq`.
# Another image with a request slot (an H7 behind Katapult, its stack in
# the DTCM) is refused.
sym() {
    awk -v n="$1" '$NF == n { s = tolower($1); sub(/^0+/, "", s); print s }' "$tmp/nm.raw"
}
stack_end=$(sym _stack_end)
stack_start=$(sym _stack_start)
bootreq=$(awk '/Name: \.kiseki_bootreq / { f = 1; next }
    f && /Name:/ { f = 0 }
    f && $1 == "Address:" { s = tolower($2); sub(/^0x0*/, "", s); print s; exit }' "$tmp/sections")
if [ "$stack_end" != 20000000 ]; then
    layout=
elif grep 'Name: \.kiseki_stack ' "$tmp/sections" >/dev/null; then
    layout=stack
elif [ -n "$bootreq" ] && [ "$bootreq" = "$stack_start" ]; then
    layout=split
else
    layout=
fi
if [ -z "$layout" ]; then
    echo "check-stack-frames: $ELF has neither .kiseki_stack nor a stack below the Katapult slot starting the SRAM (not an image with the stack below the statics)" >&2
    exit 2
fi
"$OBJDUMP" -d -C --no-show-raw-insn "$ELF" >"$tmp/dis"
# Sized code symbols, address (Thumb bit cleared) and end, sorted.
awk 'NF >= 4 && $3 ~ /^[tT]$/ {
        s = $0; sub(/^[0-9a-fA-F]+ [0-9a-fA-F]+ [tT] /, "", s)
        printf "%s %s %s\n", $1, $2, s }' "$tmp/nm.raw" | sort >"$tmp/nm"
: >"$tmp/tops"

# Input 1: the symbols; input 2 (first read of the disassembly): the
# literal words; input 3 (second read): the instructions, per unit.
rc=0
awk -v tops="$tmp/tops" -v fmax="$FRAME_MAX" -v lmax="$LEAF_MAX" -v setters="$SP_SETTERS" -v exempt="$EXEMPT" '
function hex(s,   v, i) {
    s = tolower(s); sub(/^0x/, "", s); v = 0
    for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1
    return v
}
function num(s) { sub(/^#/, "", s); if (s ~ /^-/) return -num(substr(s, 2)); return s ~ /^0x/ ? hex(s) : s + 0 }
function nregs(list,   n, a, i, r, rr) {
    sub(/^[^{]*\{/, "", list); sub(/\}.*/, "", list)
    n = split(list, a, ","); r = 0
    for (i = 1; i <= n; i++) {
        if (a[i] ~ /-/) { split(a[i], rr, "-"); gsub(/[^0-9]/, "", rr[1]); gsub(/[^0-9]/, "", rr[2]); r += rr[2] - rr[1] + 1 }
        else r++
    }
    return r
}
# The sized symbol holding address a, or 0; else gap after symbol *g.
function find(a,   lo, hi, mid) {
    lo = 1; hi = nr; gap = 0
    while (lo <= hi) {
        mid = int((lo + hi) / 2)
        if (a < rs[mid]) hi = mid - 1
        else if (a >= re[mid]) lo = mid + 1
        else return mid
    }
    gap = hi
    return 0
}
function flush(   frame) {
    if (unit == "") return
    units++
    frame = push + adj
    if (frame > 0) printf "%d\t%s\t%d\t%d\t%s\n", frame, (leaf ? "adjustment" : "push"), push, adj, name > tops
    if (bad != "") { printf "check-stack-frames: FAIL %s: SP written in a way not parsed:%s\n", name, bad; fails++ }
    if (isym && name == exempt) { if (frame > 0) printf "check-stack-frames: %s: %d bytes, exempt (hardware test of this limit)\n", name, frame; return }
    if (frame > fmax) { printf "check-stack-frames: FAIL %s: frame %d bytes (pushes %d, adjustments %d) over the budget %d\n", name, frame, push, adj, fmax; fails++ }
    else if (leaf && frame > lmax) { printf "check-stack-frames: FAIL %s: frame %d bytes with an adjustment not preceded by a push, over the leaf budget %d\n", name, frame, lmax; fails++ }
}
BEGIN { n = split(setters, s, " "); for (i = 1; i <= n; i++) setter[s[i]] = 1; fails = 0; units = 0; nr = 0; file = 0 }
FNR == 1 { file++ }
file == 1 {
    a = hex($1); a -= a % 2; e = a + hex($2)
    nm = $0; sub(/^[^ ]+ [^ ]+ /, "", nm)
    if (nm == "Reset" || nm == "HardFault") seen[nm] = 1
    if (e <= a) next
    if (nr > 0 && a < re[nr]) next   # nested in the previous one
    nr++; rs[nr] = a; re[nr] = e; rn[nr] = nm
    next
}
file == 2 {
    if ($0 ~ /^ *[0-9a-f]+:.*\.word[ \t]+0x[0-9a-f]+/) {
        a = $1; sub(/:$/, "", a); w = $0; sub(/.*\.word[ \t]+/, "", w); sub(/[ \t].*/, "", w)
        word[hex(a)] = hex(w)
    }
    next
}
/^[0-9a-f]+ <.*>:$/ { label = $0; sub(/^[0-9a-f]+ </, "", label); sub(/>:$/, "", label); next }
/^ *[0-9a-f]+:/ {
    pc = $1; sub(/:$/, "", pc)
    line = $0; sub(/^ *[0-9a-f]+:[ \t]*/, "", line)
    if (line ~ /^([0-9a-f][0-9a-f] )+/) next   # data (.word, .short): not code
    i = find(hex(pc))
    key = i ? "s" i : "g" gap
    if (key != unit) {
        flush()
        unit = key; isym = i > 0
        name = i ? rn[i] : "<code without a symbol after " (gap ? rn[gap] : "the start") ", at " pc ">"
        setname = i ? rn[i] : label
        push = 0; adj = 0; cum = 0; leaf = 0; bad = ""; delete cst
    }
    cmt = ""; if (line ~ /@/) { cmt = line; sub(/^[^@]*@[ \t]*/, "", cmt) }
    sub(/[ \t]*@.*/, "", line)
    op = line; sub(/[ \t].*/, "", op)
    args = line; if (args ~ /[ \t]/) sub(/^[^ \t]+[ \t]+/, "", args); else args = ""
    d = 0; kind = ""; rel = 0
    if (op ~ /^push/ || (op ~ /^stmdb/ && args ~ /^sp!/)) { d = 4 * nregs(args); kind = "push" }
    else if (op ~ /^str/ && args ~ /\[sp, #-[0-9x]+\]!/) { m = args; sub(/.*\[sp, #-/, "", m); sub(/\].*/, "", m); d = num(m); kind = "push" }
    else if (op ~ /^pop/ || (op ~ /^ldm/ && args ~ /^sp!/)) { rel = 4 * nregs(args) }
    else if (op ~ /^ldr/ && args ~ /\[sp\], #/) { m = args; sub(/.*\[sp\], #/, "", m); rel = num(m) }
    else if (op ~ /^(sub|add)/ && args ~ /^sp, (sp, )?#/) {
        m = args; sub(/.*#/, "", m)
        if (op ~ /^sub/) { d = num("#" m); kind = "adjust" } else rel = num("#" m)
    }
    else if (op ~ /^(sub|add)/ && args ~ /^sp, (sp, )?r[0-9]+$/) {
        r = args; sub(/.*, /, "", r)
        if (!(r in cst)) bad = bad " " pc ":" op " " args " (" r " not set by the instructions right before)"
        else {
            v = cst[r]; if (v >= 2147483648) v -= 4294967296
            if (op ~ /^add/) v = -v
            if (v > 0) { d = v; kind = "adjust" } else rel = -v
        }
    }
    else if ((args ~ /^sp($|,)/ && op !~ /^(stm|ldm|cmp|cmn|tst|teq)/) || args ~ /^sp!/ \
             || (op ~ /^msr/ && args ~ /^(msp|psp)/) || args ~ /\[sp[^]]*\]!/ || args ~ /\[sp\], /) {
        if (!(setname in setter)) bad = bad " " pc ":" op " " args
    }
    if (d > 0) {
        if (kind == "adjust" && cum <= 0) leaf = 1
        if (kind == "push") push += d; else adj += d
        cum += d
    }
    cum -= rel
    # Constants for a register-sized adjustment: kept only across the
    # instructions known to set them; any other instruction forgets all.
    set = 0
    if (args ~ /^r[0-9]+, /) {
        r = args; sub(/,.*/, "", r)
        if (op ~ /^movw$/ && args ~ /, #[-0-9x]+$/) { m = args; sub(/.*#/, "", m); cst[r] = num("#" m); set = 1 }
        else if (op ~ /^movt$/ && (r in cst) && args ~ /, #[0-9x]+$/) { m = args; sub(/.*#/, "", m); cst[r] = cst[r] % 65536 + num("#" m) * 65536; set = 1 }
        else if (op ~ /^movs?(\.w)?$/ && args ~ /, #[0-9x]+$/) { m = args; sub(/.*#/, "", m); cst[r] = num("#" m); set = 1 }
        else if (op ~ /^ldr(\.w)?$/ && args ~ /^r[0-9]+, \[pc/ && cmt ~ /^0x[0-9a-f]+/) {
            a = cmt; sub(/[ \t].*/, "", a)
            if (hex(a) in word) { cst[r] = word[hex(a)]; set = 1 }
        }
    }
    if (!set) delete cst
    next
}
END {
    flush()
    if (units < 20 || !("Reset" in seen) || !("HardFault" in seen)) {
        printf "check-stack-frames: no code seen (%d units, Reset %s, HardFault %s): refused, not passed\n", units, ("Reset" in seen) ? "found" : "missing", ("HardFault" in seen) ? "found" : "missing"
        exit 2
    }
    exit fails > 0
}
' "$tmp/nm" "$tmp/dis" "$tmp/dis" || rc=$?
echo "check-stack-frames: largest frames (budget $FRAME_MAX, after an unpushed adjustment $LEAF_MAX):"
sort -rn "$tmp/tops" | head -6 | awk -F'\t' '{ n = $5; if (length(n) > 100) n = substr(n, 1, 100) "..."; printf "check-stack-frames:   %5d  %s first, pushes %d, adjustments %d  %s\n", $1, $2, $3, $4, n }'
exit $rc
