#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# SRAM placement guard for the RP2040 images (K-1024), no hardware needed.
#
# Usage: fw/check-rp-ram.sh <ELF> (scripts/check-fw.sh passes the ELF of
# every test config). Only RP2040 images (ARMv6-M with a `.boot2`
# section) are checked; every other image passes with a note.
#
# Why. An RP2040 image runs wholly from SRAM (docs/rp2040.md, "Image in
# SRAM"): a flash (XIP) read costs a serial transfer of microseconds on a
# cache miss, and none is possible while the flash is out of XIP mode.
# fw/kiseki-fw-rp/build.rs places every `.text`, `.rodata` and
# `.HardFault.*` input section in `.kiseki_ram` by pattern; an update of
# embassy-rp or cortex-m-rt (a renamed section, a new `.text` placement, a
# `set-vtor` feature) could make that silently stop matching. This script
# checks the linked image from the outside:
#  * the code left in flash is exactly cortex-m-rt's `Reset`, the boot
#    code (`__wrap___pre_init` and its two helpers) and lld's two
#    long-branch thunks `Reset` calls through: FLASH_CODE below;
#  * the `.text` output section (flash) is at most TEXT_MAX bytes and the
#    `.rodata` output section (flash) is empty;
#  * the data symbols in flash are the second stage (`embassy_rp::BOOT2`,
#    which embassy-rp's flash driver copies) and the vector table's:
#    FLASH_DATA below (and zero-sized linker markers);
#  * every other function symbol is in the SRAM (the SRAM image, or
#    `.data`, where embassy-rp's RAM functions are), and HardFault,
#    DefaultHandler and SysTick are in the SRAM image;
#  * no branch (`b`, `bl`, `b<cc>`) in the SRAM image targets flash, and no
#    literal word in it is the address of a flash function (a function
#    pointer into flash). A literal word is not checked against the flash
#    range as a whole: 0x1000_0000 is also the constant 1 << 28;
#  * the stack starts the SRAM (`_stack_end` = 0x2000_0000), the SRAM
#    image starts right above it (`_stack_start` = `__kiseki_ram_start`),
#    and the stack has at least 16 KiB (build.rs STACK_MIN_BYTES).
#
# Updating FLASH_CODE: only with the reason in the commit message, after
# checking that the new symbol runs before the SRAM copy exists (the boot
# path) and nowhere else.
set -eu
if [ $# -ne 1 ]; then
    echo "usage: $0 <ELF> (the image to check; scripts/check-fw.sh passes it)" >&2
    exit 2
fi
ELF=$1
TEXT_MAX=96
STACK_MIN=16384
FLASH_CODE='Reset __stext __etext __wrap___pre_init kiseki_copy_checked kiseki_write_wait __Thumbv6MABSLongThunk___wrap___pre_init __Thumbv6MABSLongThunk_main'
FLASH_DATA='embassy_rp::BOOT2 __vector_table __RESET_VECTOR __EXCEPTIONS __exceptions __eexceptions __INTERRUPTS __srodata __erodata __veneer_base __veneer_limit'

fail() {
    echo "check-rp-ram: $*" >&2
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
    "ARM v6-M" | "ARM v6S-M") ;;
    "ARM v7" | "ARM v7E-M" | "ARM v8-M Baseline" | "ARM v8-M Mainline")
        echo "check-rp-ram: $arch image, not an RP2040 (ARMv6-M), nothing to check"
        exit 0
        ;;
    "") fail "$ELF: no CPU_arch attribute, cannot tell whether it is an RP2040 image" ;;
    *) fail "$ELF: CPU_arch '$arch' not known to this script" ;;
esac

# Section name, address, size (hex address, decimal size).
sections=$("$READOBJ" -S "$ELF" | awk '
    /^ *Name: / { n = $2 } /^ *Address: / { a = $2 } /^ *Size: / { print n, a, $2 }') ||
    fail "$READOBJ -S $ELF failed"
if ! printf '%s\n' "$sections" | grep -q '^\.boot2 '; then
    echo "check-rp-ram: ARMv6-M image without a .boot2 section: an STM32G0 image, nothing to check"
    exit 0
fi
printf '%s\n' "$sections" | grep -q '^\.kiseki_ram ' ||
    fail "$ELF: RP2040 image without the .kiseki_ram section (fw/kiseki-fw-rp/build.rs ram_image_sections)"

syms=$("$NM" -C "$ELF") || fail "$NM $ELF failed"
dis=$(mktemp)
trap 'rm -f "$dis"' EXIT
"$OBJDUMP" -d --no-show-raw-insn -j .kiseki_ram "$ELF" >"$dis" || fail "$OBJDUMP -d $ELF failed"

{
    printf '%s\n' "$sections" | sed 's/^/S /'
    printf '%s\n' "$syms" | sed 's/^/N /'
    sed 's/^/D /' "$dis"
} | awk -v text_max="$TEXT_MAX" -v stack_min="$STACK_MIN" -v code="$FLASH_CODE" -v data="$FLASH_DATA" '
    function hex(s,   i, v) { v = 0; s = tolower(s); sub(/^0x/, "", s); for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
    function err(m) { printf "check-rp-ram: %s\n", m > "/dev/stderr"; bad = 1 }
    function in_flash(a) { return a >= FLASH && a < FLASH_END }
    BEGIN {
        FLASH = hex("10000000"); FLASH_END = hex("11000000")
        SRAM = hex("20000000"); SRAM_END = hex("20042000")
        n = split(code, c, " "); for (i = 1; i <= n; i++) okcode[c[i]] = 1
        n = split(data, d, " "); for (i = 1; i <= n; i++) okdata[d[i]] = 1
        bad = 0; nf = 0; nb = 0; nl = 0
    }
    $1 == "S" { size[$2] = $4 + 0; next }
    $1 == "N" && NF >= 4 {
        a = hex($2); t = $3; name = $4
        for (i = 5; i <= NF; i++) name = name " " $i
        addr[name] = a
        if (t ~ /^[tT]$/) { fn[name] = a; ftype[name] = t }
        else if (t ~ /^[rRdDbB]$/ && in_flash(a) && !(name in okdata))
            err(sprintf("data symbol %s at %s in flash (only the second stage and the vector table belong there)", name, $2))
        next
    }
    $1 == "D" {
        # "addr: mnemonic operands": a branch with a numeric target, or a
        # literal word.
        line = $0; sub(/^D /, "", line)
        if (match(line, /^ *[0-9a-f]+:[ \t]+/)) {
            at = substr(line, 1, RLENGTH); sub(/:.*/, "", at); gsub(/ /, "", at)
            rest = substr(line, RLENGTH + 1)
            # Data words keep their bytes even with --no-show-raw-insn.
            sub(/^([0-9a-f][0-9a-f] )+[ \t]*/, "", rest)
            split(rest, w, /[ \t]+/)
            if (w[1] ~ /^b(l|eq|ne|cs|hs|cc|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le|al)?(\.n|\.w)?$/ && w[2] ~ /^0x[0-9a-f]+$/) {
                nb++
                if (in_flash(hex(w[2]))) err(sprintf("%s at 0x%s in the SRAM image branches to flash (%s)", w[1], at, rest))
            } else if (w[1] == ".word" && w[2] ~ /^0x[0-9a-f]+$/) {
                nl++; lit[hex(w[2])] = lit[hex(w[2])] " 0x" at
            }
        }
        next
    }
    END {
        rs = addr["__kiseki_ram_start"]; re = addr["__kiseki_ram_end"]
        ss = addr["_stack_start"]; se = addr["_stack_end"]
        if (rs == 0 || re <= rs) err("__kiseki_ram_start/__kiseki_ram_end missing or empty")
        if (se != hex("20000000")) err("_stack_end not at 0x20000000 (the stack must start the SRAM)")
        if (ss != rs) err("_stack_start is not __kiseki_ram_start (the SRAM image must start right above the stack)")
        if (ss - se < stack_min) err(sprintf("stack %d bytes, below %d", ss - se, stack_min))
        if (size[".text"] > text_max) err(sprintf(".text (flash) %d bytes, above %d", size[".text"], text_max))
        if (size[".rodata"] != 0) err(sprintf(".rodata (flash) %d bytes, not empty", size[".rodata"]))
        for (k in okcode) if (k ~ /^(Reset|__wrap___pre_init)$/ && !(k in fn)) err(k " not found")
        for (name in fn) {
            a = fn[name]
            if (in_flash(a)) {
                nf++
                if (!(name in okcode)) err(sprintf("function %s at 0x%08x runs from flash (only the boot path may: FLASH_CODE)", name, a))
                # A pointer to it from the SRAM image (Thumb bit set).
                if ((a + 1) in lit) err(sprintf("the SRAM image holds the address of flash function %s (at%s)", name, lit[a + 1]))
            } else if (a < SRAM || a >= SRAM_END) {
                err(sprintf("function %s at 0x%08x neither in flash nor in the SRAM", name, a))
            }
        }
        split("HardFault DefaultHandler SysTick", h, " ")
        for (i = 1; i <= 3; i++) if (!(h[i] in fn) || fn[h[i]] < rs || fn[h[i]] >= re) err(h[i] " not in the SRAM image")
        # A parser that matches nothing would pass every image: a changed
        # llvm-objdump format must fail here, not go unnoticed (the
        # self-test, check-rp-ram-test.sh, feeds it such output).
        if (nb == 0) err("no branch parsed in the disassembly of .kiseki_ram (did the llvm-objdump format change?)")
        if (nl == 0) err("no literal word parsed in the disassembly of .kiseki_ram (did the llvm-objdump format change?)")
        if (bad) exit 1
        printf "check-rp-ram: %d flash functions (the boot path), .text %d bytes, .rodata empty; SRAM image 0x%08x..0x%08x above the stack 0x%08x..0x%08x (%d bytes); %d branches and %d literal words checked\n", nf, size[".text"], rs, re, se, ss, ss - se, nb, nl
    }
' || fail "$ELF: SRAM placement wrong (docs/rp2040.md \"Image in SRAM\")"

# The step pulse wait of an image with motors (`kiseki_fw_rp::stepper::
# step_wait`; docs/rp2040.md "Step pulse timing"): the pulse-width
# argument assumes its loop is exactly `subs rN, #1` followed by `bne` back
# to that `subs` (3 cycles per pass taken, 2 for the last; RP2040 datasheet
# 2.4.3, Table 82, printed pp. 72-74), at an 8-byte aligned address, the
# only backward branch of the function, with no call in it; and that the
# burst output calls it at least three times (DIR setup, STEP high, STEP
# low), always at its entry.
#
# The count rule: the loop register is loaded by a `movs rN, #imm` with
# imm >= STEP_WAIT_MIN (11 passes: 32 cycles = 256 ns at 125 MHz) inside
# the function, and the instructions from the entry to the loop are only
# the frame setup (`push`, `add r7, sp, #0x0`), that one `movs` and
# alignment padding (`mov r8, r8`, `nop`) after it. So the count is a
# constant of the function and no call site passes anything the loop
# uses. Any other instruction before the loop (a load from a literal
# pool, an arithmetic change of the count, a second `movs`) or no such
# `movs` (the generic form, the count passed in by the callers) fails
# as "count not established": the check must prove the count, not merely
# find no short one. An image without motors has no such function and
# passes this part with a note.
STEP_WAIT_MIN=11
wait_sym=$(printf '%s\n' "$syms" | awk '$3 == "kiseki_fw_rp::stepper::step_wait" { print $1 }')
if [ -z "$wait_sym" ]; then
    echo "check-rp-ram: no step_wait (an image without motors): pulse wait not checked"
    exit 0
fi
mangled=$("$NM" "$ELF" | awk -v a="$wait_sym" '$1 == a && $3 ~ /step_wait/ { print $3; exit }')
[ -n "$mangled" ] || fail "step_wait at $wait_sym: no mangled symbol found"
wdis=$("$OBJDUMP" -d --no-show-raw-insn --disassemble-symbols="$mangled" "$ELF") ||
    fail "$OBJDUMP --disassemble-symbols=$mangled failed"
calls=$(grep -c "bl[[:space:]].*<$mangled>" "$dis" || true)
# A call into the middle of the function would skip the count's `movs`.
midcalls=$(grep -c "bl[[:space:]].*<$mangled+" "$dis" || true)
printf '%s\n' "$wdis" | awk -v min="$STEP_WAIT_MIN" -v calls="$calls" -v midcalls="$midcalls" '
    function hex(s,   i, v) { v = 0; s = tolower(s); sub(/^0x/, "", s); for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
    function err(m) { printf "check-rp-ram: step_wait: %s\n", m > "/dev/stderr"; bad = 1 }
    BEGIN { n = 0; done = 0; bad = 0 }
    done { next }
    /^ *[0-9a-f]+:[ \t]/ {
        line = $0
        match(line, /^ *[0-9a-f]+:/); at = substr(line, 1, RLENGTH); sub(/:$/, "", at); gsub(/ /, "", at)
        rest = substr(line, RLENGTH + 1); sub(/^[ \t]+/, "", rest)
        split(rest, w, /[ \t,]+/)
        n++; addr[n] = hex(at); op[n] = w[1]; a1[n] = w[2]; a2[n] = w[3]; a3[n] = w[4]; txt[n] = rest
        # The function ends at its return (objdump runs on into the padding).
        if ((w[1] == "pop" && rest ~ /pc}/) || (w[1] == "bx" && w[2] == "lr")) done = 1
    }
    END {
        if (n == 0) { err("no instruction parsed (did the llvm-objdump format change?)"); exit 1 }
        if (!done) err("no return found")
        back = 0
        for (i = 1; i <= n; i++) {
            if (op[i] ~ /^(bl|blx)$/) err("a call inside the wait: " txt[i])
            if (op[i] ~ /^b/ && a1[i] ~ /^0x[0-9a-f]+$/ && hex(a1[i]) <= addr[i]) { back++; bi = i }
        }
        if (back != 1) { err(sprintf("%d backward branches, expected exactly the loop'\''s one", back)); exit 1 }
        t = hex(a1[bi])
        if (op[bi] != "bne") err("the loop branch is " op[bi] ", not bne")
        if (bi < 2 || addr[bi - 1] != t) err("the loop is not the two instructions before and at its branch")
        else if (!(op[bi - 1] == "subs" && a2[bi - 1] == "#0x1")) err("the loop body is \"" txt[bi - 1] "\", not subs rN, #0x1")
        if (t % 8 != 0) err(sprintf("the loop at 0x%08x is not 8-byte aligned", t))
        # The count: one `movs reg, #imm` between the frame setup and the
        # loop, followed only by padding (the rule in the header).
        reg = a1[bi - 1]; cnt = 0; ci = 0
        for (i = 1; i < bi - 1; i++) {
            if (op[i] == "push" && cnt == 0) continue
            if (op[i] == "add" && a1[i] == "r7" && a2[i] == "sp" && a3[i] == "#0x0" && cnt == 0) continue
            if ((op[i] == "mov" && a1[i] == "r8" && a2[i] == "r8") || op[i] == "nop") continue
            if (op[i] == "movs" && a1[i] == reg && a2[i] ~ /^#/ && cnt == 0) { cnt = 1; ci = i; continue }
            err(sprintf("count not established: \"%s\" before the loop (only the frame setup, one movs %s, #imm and padding may precede it)", txt[i], reg))
        }
        if (ci == 0) err(sprintf("count not established: no movs %s, #imm before the loop (a count passed in by the callers is not checked)", reg))
        else {
            v = a2[ci]; sub(/^#/, "", v)
            c = (v ~ /^0x/) ? hex(v) : v + 0
            if (c < min) err(sprintf("count %s loaded as %s, below %d passes", reg, a2[ci], min))
        }
        if (calls + 0 < 3) err(sprintf("called %d times from the SRAM image, expected at least 3 (DIR setup, STEP high, STEP low)", calls))
        if (midcalls + 0 > 0) err(sprintf("%d calls into the middle of the function (past the count)", midcalls))
        if (bad) exit 1
        printf "check-rp-ram: step_wait loop \"%s; %s\" at 0x%08x, count \"%s\", called %d times\n", txt[bi - 1], op[bi], t, txt[ci], calls
    }
' || fail "$ELF: the step pulse wait is not the loop docs/rp2040.md \"Step pulse timing\" assumes"
