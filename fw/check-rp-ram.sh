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

# Core 1 (docs/rp2040.md, "Two cores") runs the motion tick and nothing
# else, takes no critical section, and stays inside its stack. Checked on
# the instructions of the linked image (so LTO's inlining is seen), every
# executable section disassembled (`.kiseki_ram`, the RAM functions in
# `.data`, the boot code).
#
# The walk. From core 1's roots, every instruction control can reach:
# fall-through, branches and calls (`b`, `b<cc>`, `bl`) to any address
# that is a disassembled instruction, the middle of another function
# included (that function is then walked from there). A call falls
# through only once the callee is seen to return (a return reached in it,
# or a tail branch to a function that returns), so the bytes after a call
# to a function that never returns (a panic) are not taken for code. Not
# walked: what follows an unconditional transfer (`b`, `pop {..., pc}`,
# `bx`, `mov pc`, `udf`) unless something branches there; data words.
# An indirect transfer (`blx rN`, `bx rN` other than `bx lr`, `mov pc`
# or `add pc` with a register) fails the check, except:
#  * a jump table: `mov pc, rN` or `add pc, rN` whose rN, followed back
#    through the sixteen instructions before it in the same function with
#    no branch between, comes from a load through a PC-relative base: rN
#    is last written by `ldr`, `ldrh` or `ldrb rN, [rT, ...]` (possibly
#    scaled after it by `lsls rN, rN, #i`, moved by `mov rN, rM`, or
#    spilled to a stack slot by `str rM, [sp, ...]` and reloaded from the
#    same slot), and rT is last written before that load by `adr rT` or
#    `add rT, pc`. Any other write on the way fails. The compiler's switch
#    lowering, whose targets are its own function's code: every
#    instruction of that function is then walked. Not checked: that the
#    table's entries land in the function (the disassembly does not show
#    where a table ends: a literal pool follows it directly);
#  * the transfers in CORE1_INDIRECT below, one per line as
#    `function~instruction~target~reason`, followed to the target once the
#    nearest instruction before it (within eight, same function) that
#    names the register first is an `ldr` from a literal holding the
#    target's address (Thumb bit set); anything else there fails.
# A branch to an address with no disassembled instruction (the ROM, a
# section not executable, the middle of an instruction) fails.
#
# 1. No critical section, no log. From SysTick and `core1_main` (this
# crate's entry, kept out of line for this), up to the panic entry
# (`core::panicking::panic_fmt`, `rust_begin_unwind`: the fault path,
# which forces the pins before anything else and logs only on core 0),
# no instruction reached is a `cpsid`, no function reached holds the
# literal word 0xd000017c (hardware spinlock 31) or is
# `_critical_section_1_0_acquire` or `_defmt_acquire`. embassy-rp's
# critical section masks interrupts on the calling core and spins on
# spinlock 31, which core 0 holds in each of its own, so one taken on core
# 1 would stall the tick behind core 0; the defmt logger's gate is one.
# Not covered: embassy-rp's `core1_startup`, which runs before
# `core1_main` and takes one critical section (`gpio::init` sets an NVIC
# priority under one) before the tick exists.
#
# 2. The stack bound. Walked again from every root core 1 can run, with no
# stop at the panic entry (the panic and fault handlers run on the same
# stack): the thread (`core1_startup`, the launch closure, `core1_main`),
# the handlers (SysTick; DefaultHandler for any other exception, from its
# vector entry: cortex-m-rt's trampoline, found by the address of the
# symbol `DefaultHandler` because the disassembly may label that address
# with another symbol there, such as `__kiseki_ram_start`) and HardFault.
# A function's frame is every push and SP decrement among its reached
# instructions (on every path at once: an overestimate): `push` (a
# register range, which llvm-objdump does not print, fails rather than
# be miscounted), `sub sp, #imm`, `add sp, rN` with a negative constant loaded
# from a literal by the instruction before; an SP write it cannot follow
# (`mov sp`, `msr msp`, `sub sp, rN`, `add sp, rN` without that literal)
# fails, except HardFault's own `mov sp` (to the top of the stack) and a
# return to the frame pointer (`subs rN, r7, #i` [`subs rN, #j`] `mov sp,
# rN` with i + j at most r7's offset from SP after the push: a release).
# A function's depth is its frame plus the deepest of the functions it
# reaches; a recursion fails. Then:
#   bound = max(LAUNCH + thread + 36 + max(SysTick, DefaultHandler) + 36,
#               HardFault)
# LAUNCH (8) is the two words `spawn_core1` puts on the stack's top for
# `core1_startup`; 36 is an exception frame (32 bytes and 4 of alignment):
# one for the handler preempting the thread at its deepest, one for a
# fault at the handler's deepest, whose entry stacks a frame before it
# moves SP to the top of the stack (`panic.rs`), where HardFault's own
# path starts. The bound must be at most CORE1_LIMIT, half the stack:
# the bound is an overestimate of what the code can do, the other half is
# room for the code to grow and for whatever the frame model misses
# before an overflow could follow, and it is what the guard alone cannot
# give (below). The largest single frame plus an exception frame must fit
# in CORE1_PAD, the unused bytes below the stack (core1.rs `PAD_BYTES`):
# the guard faults only on an access into its 32 bytes, so the one frame
# that steps over it lands in the pad. Calls made from below the guard go
# further down unguarded: the pad does not contain an overflow, the bound
# does. The static
# `kiseki_fw_rp::core1::STACK` must be the pad and the stack (its size
# CORE1_PAD + CORE1_STACK, plus up to 32 bytes for the cell's flag), which
# holds CORE1_STACK and CORE1_PAD to core1.rs's numbers.
#
# 3. The precise-pio step output (`kiseki_fw_rp::pio_step::Steps`'s
# entry points, in the images that have it): walked from them as in 1,
# no function reached is a 64-bit division or multiply helper
# (`__aeabi_uldivmod`, `__aeabi_ldivmod`, `__aeabi_lmul`: hundreds of
# cycles a call on the Cortex-M0+, per sample on the tick's hot path) or
# a panic entry (`core::panicking::*`, the `unwrap`/`expect` and slice
# index failures, `core::cell::panic_*`, `rust_begin_unwind`: device code
# has no panic on any input). Not checked for the rest of core 1:
# fw-core's own code still reaches some (an issue in the tracker).
#
# An image without core 1's entry fails.
CORE1_STACK=8192
CORE1_PAD=1024
CORE1_LIMIT=$((CORE1_STACK / 2))
CORE1_INDIRECT='HardFault~bx r2~kiseki_fw_rp::panic::hard_fault_entry~the entry (panic.rs, assembly) branches to its Rust handler through a literal: ldr r2, =hard_fault_entry'
cdis=$(mktemp)
trap 'rm -f "$dis" "$cdis"' EXIT
"$OBJDUMP" -d -C --no-show-raw-insn "$ELF" >"$cdis" || fail "$OBJDUMP -d -C $ELF failed"
ssyms=$("$NM" -S -C "$ELF") || fail "$NM -S $ELF failed"
{
    printf '%s\n' "$ssyms" | sed 's/^/N /'
    sed 's/^/D /' "$cdis"
} | awk -v cs_roots='SysTick|kiseki_fw_rp::core1::core1_main' \
    -v thread_root='embassy_rp::multicore::spawn_core1::core1_startup' \
    -v handler_roots='SysTick|DefaultHandler' -v vectors='DefaultHandler' \
    -v fault_root='HardFault' \
    -v forbid='_critical_section_1_0_acquire|_defmt_acquire' \
    -v stops='core::panicking::panic_fmt|__rustc::rust_begin_unwind|rust_begin_unwind' \
    -v allowed="$CORE1_INDIRECT" -v stack_bytes="$CORE1_STACK" -v pad="$CORE1_PAD" \
    -v limit="$CORE1_LIMIT" -v stack_sym='kiseki_fw_rp::core1::STACK' \
    -v step_roots='<kiseki_fw_rp::pio_step::Steps>::push|<kiseki_fw_rp::pio_step::Steps>::begin|<kiseki_fw_rp::pio_step::Steps>::end|<kiseki_fw_rp::pio_step::Steps>::halt' \
    -v step_forbid='__aeabi_uldivmod|__aeabi_ldivmod|__aeabi_lmul' '
    function hex(s,   i, v) { v = 0; s = tolower(s); sub(/^0x/, "", s); for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
    function num(s) { sub(/^#/, "", s); return (s ~ /^0x/) ? hex(s) : s + 0 }
    # Each message once (the walk repeats until it settles).
    function err(m) { if (!(m in said)) printf "check-rp-ram: core 1: %s\n", m > "/dev/stderr"; said[m] = 1; bad = 1 }
    function at(a) { return sprintf("0x%08x in %s", a, fn[a]) }
    function isbr(o) { return o ~ /^b(l|eq|ne|cs|hs|cc|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le|al)?(\.n|\.w)?$/ }
    function iscond(o) { return o ~ /^b(eq|ne|cs|hs|cc|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le)(\.n|\.w)?$/ }
    function isret(a) { return (op[a] == "bx" && a1[a] == "lr") || (op[a] == "pop" && txt[a] ~ /pc\}/) || (op[a] == "mov" && a1[a] == "pc" && a2[a] == "lr") }
    # The function named R or a monomorphisation of it ("R::<...>").
    function named(f, r) { return f == r || index(f, r "::<") == 1 }
    # A jump table at A: the register flow in the header. The value in R
    # is followed back from the transfer: through moves, in-place shifts
    # and a stack spill to the table load, then from the load to its base.
    function writes(p, r) {
        if (op[p] ~ /^(str|strh|strb|cmp|cmn|tst|push|nop)$/) return 0
        if (op[p] ~ /^(pop|ldm|ldmia)$/) return index(txt[p], r) > 0
        return a1[p] == r
    }
    function jumptable(a,   p, i, r, phase, m, mem, slot, t) {
        r = a2[a]; phase = "value"
        p = pv[a]
        for (i = 0; i < 16 && p != "" && fn[p] == fn[a]; i++) {
            if (isbr(op[p]) || isret(p) || op[p] ~ /^\./) return 0
            mem = ""
            if (match(txt[p], /\[[^]]*\]/)) mem = substr(txt[p], RSTART, RLENGTH)
            if (phase == "spill") {
                # The nearest store to the slot gives the spilled register.
                if (op[p] == "str" && mem == slot) { r = a1[p]; phase = "value" }
                else if (writes(p, "sp")) return 0
            } else if (writes(p, r)) {
                if (phase == "base") return op[p] == "adr" || (op[p] == "add" && a2[p] == "pc" && a3[p] == "")
                if (op[p] ~ /^ldr[hb]?$/ && match(mem, /^\[r[0-7]/)) { t = substr(mem, 2, 2); if (!match(mem, /^\[r[0-7], (r[0-7]|#)/) && mem != "[" t "]") return 0; r = t; phase = "base" }
                else if (op[p] == "ldr" && mem ~ /^\[sp(, #[0-9a-fx]+)?\]$/) { slot = mem; phase = "spill" }
                else if (op[p] == "lsls" && a2[p] == r && a3[p] ~ /^#/) { }
                else if (op[p] == "mov" && a2[p] ~ /^r[0-7]$/ && a3[p] == "") r = a2[p]
                else return 0
            }
            p = pv[p]
        }
        return 0
    }
    # The nearest instruction before A (within eight, same function) that
    # names register R first is an ldr from a literal word V.
    function loads(a, r, v,   p, i) {
        p = pv[a]
        for (i = 0; i < 8 && p != "" && fn[p] == fn[a]; i++) {
            if (a1[p] == r) return op[p] == "ldr" && (p in lit) && (lit[p] in word) && word[lit[p]] == v
            p = pv[p]
        }
        return 0
    }
    # Control reaches B from the instruction at FROM.
    function reach(b, from) {
        if (!(b in op)) { err(sprintf("flow from %s reaches 0x%08x, where no instruction is disassembled", at(from), b)); return }
        if (fn[b] != fn[from] && !((fn[from], fn[b]) in edge)) { edge[fn[from], fn[b]] = 1; elist[fn[from]] = elist[fn[from]] SUBSEP fn[b] }
        if (b in reached) return
        reached[b] = 1; rfn[fn[b]] = 1
        if (!(usestops && (fn[b] in stop))) q[qt++] = b
    }
    # Every instruction reachable from the roots (names, "|"-separated);
    # with US, not into the stop functions. Repeated until the set of
    # functions that return stops growing.
    function walk(roots, us,   r, nr, i, k, a, o, t, j, key, hit, changed, more) {
        usestops = us
        do {
            delete reached; delete rfn; delete edge; delete elist; delete whole; delete ind; qh = 0; qt = 0
            nr = split(roots, r, "|")
            for (i = 1; i <= nr; i++) {
                hit = 0
                for (k in start) if (named(k, r[i]) && (start[k] in op)) { hit = 1; a = start[k]; if (!(a in reached)) { reached[a] = 1; rfn[k] = 1; q[qt++] = a } }
                if (!hit) err("root " r[i] " not found in the disassembly")
            }
            while (qh < qt) {
                a = q[qh++]; o = op[a]
                if (o ~ /^\./) continue
                if (isbr(o)) {
                    if (a1[a] !~ /^0x/) { err("branch without a target at " at(a) ": " txt[a]); continue }
                    t = hex(a1[a]); reach(t, a)
                    if ((o == "bl" && (t in fn) && (fn[t] in ret)) || iscond(o)) {
                        if (a in nxt) reach(nxt[a], a); else err("code runs off the end at " at(a))
                    }
                    continue
                }
                if (isret(a) || o == "udf" || o == "bkpt") continue
                if (o == "blx" || o == "bx" || a1[a] == "pc") {
                    if (a1[a] == "pc" && (o == "mov" || o == "add") && jumptable(a)) {
                        if (!(fn[a] in whole)) { whole[fn[a]] = 1; for (j in fn) if (fn[j] == fn[a]) reach(j + 0, a) }
                        continue
                    }
                    key = fn[a] "~" o " " a1[a]
                    if (key in allow) {
                        if (!(allow[key] in start)) { err("the target " allow[key] " of " txt[a] " in " fn[a] " (CORE1_INDIRECT) is not in the image"); continue }
                        if (!loads(a, a1[a], start[allow[key]] + 1)) { err(sprintf("%s at %s does not branch to %s: no ldr %s from a literal holding its address before it (CORE1_INDIRECT)", txt[a], at(a), allow[key], a1[a])); continue }
                        reach(start[allow[key]], a)
                        if (o == "blx" && (allow[key] in ret) && (a in nxt)) reach(nxt[a], a)
                        continue
                    }
                    ind[a] = 1
                    if (o == "blx" && (a in nxt)) reach(nxt[a], a)
                    continue
                }
                if (a in nxt) reach(nxt[a], a); else err("code runs off the end at " at(a))
            }
            changed = 0
            for (a in reached) if (isret(a) && !(fn[a] in ret)) { ret[fn[a]] = 1; changed = 1 }
            do {
                more = 0
                for (a in reached) if ((op[a] == "b" || op[a] ~ /^b\.[nw]$/ || iscond(op[a])) && a1[a] ~ /^0x/) {
                    t = hex(a1[a])
                    if ((t in fn) && fn[t] != fn[a] && (fn[t] in ret) && !(fn[a] in ret)) { ret[fn[a]] = 1; more = 1; changed = 1 }
                }
            } while (more)
        } while (changed)
    }
    # The frame of F (the rule in the header); an SP write it cannot
    # follow is noted in unb[F].
    function frame(f,   a, s, v, p, fp) {
        s = 0; fp = -1
        for (a in reached) if (fn[a] == f && op[a] == "add" && a1[a] == "r7" && a2[a] == "sp") fp = num(a3[a])
        for (a in reached) {
            if (fn[a] != f) continue
            if (op[a] == "push" && txt[a] ~ /-/) { unb[f] = unb[f] sprintf(" 0x%08x %s (a register range);", a, txt[a]); continue }
            if (op[a] == "push") { v = txt[a]; s += 4 * (gsub(/,/, ",", v) + 1); continue }
            if (op[a] == "sub" && a1[a] == "sp" && a2[a] ~ /^#/) { s += num(a2[a]); continue }
            if (op[a] == "sub" && a1[a] == "sp" && a2[a] == "sp" && a3[a] ~ /^#/) { s += num(a3[a]); continue }
            if (op[a] == "add" && a1[a] == "sp" && a2[a] ~ /^#/) continue
            if (op[a] == "add" && a1[a] == "sp" && a2[a] ~ /^r[0-7]$/ && a3[a] == "") {
                p = pv[a]
                if (op[p] == "ldr" && a1[p] == a2[a] && (p in lit) && (lit[p] in word)) {
                    v = word[lit[p]]
                    if (v >= 2147483648) s += 4294967296 - v
                    continue
                }
            }
            if (op[a] == "mov" && a1[a] == "sp" && f == fault_root) continue
            if (op[a] == "mov" && a1[a] == "sp") {
                p = pv[a]; v = 0
                if (op[p] == "subs" && a1[p] == a2[a] && a2[p] ~ /^#/ && a3[p] == "") { v = num(a2[p]); p = pv[p] }
                if (op[p] == "subs" && a1[p] == a2[a] && a2[p] == "r7" && a3[p] ~ /^#/ && fp >= 0 && v + num(a3[p]) <= fp) continue
            }
            if (a1[a] == "sp" || (op[a] == "msr" && a1[a] ~ /sp$/)) unb[f] = unb[f] sprintf(" 0x%08x %s;", a, txt[a])
        }
        return s
    }
    function depth(f,   n, i, e, d, best, c) {
        if (f in memo) return memo[f]
        if (f in onstk) { err("recursion through " f " (the stack cannot be bounded)"); return 0 }
        onstk[f] = 1; best = 0; c = ""
        n = split(elist[f], e, SUBSEP)
        for (i = 2; i <= n; i++) { d = depth(e[i]); if (d > best) { best = d; c = e[i] } }
        delete onstk[f]
        memo[f] = fr[f] + best; deeper[f] = c
        return memo[f]
    }
    # The deepest of the roots R ("|"-separated): its depth, its name in
    # top[R].
    function deepest(roots,   r, n, i, k, d, b) {
        n = split(roots, r, "|"); b = 0; top[roots] = ""
        for (i = 1; i <= n; i++) for (k in start) if (named(k, r[i]) && (k in rfn)) { d = depth(k); if (top[roots] == "" || d > b) { b = d; top[roots] = k } }
        return b
    }
    function chain(f,   s) { s = ""; for (; f != ""; f = deeper[f]) s = s sprintf("\ncheck-rp-ram:   %5d %s", fr[f], substr(f, 1, 100)); return s }
    BEGIN {
        bad = 0; nfn = 0; prev = ""
        n = split(allowed, al, "\n")
        for (i = 1; i <= n; i++) if (al[i] != "") { split(al[i], x, "~"); allow[x[1] "~" x[2]] = x[3] }
        n = split(stops, st, "|"); for (i = 1; i <= n; i++) stop[st[i]] = 1
        n = split(forbid, fb, "|"); for (i = 1; i <= n; i++) badfn[fb[i]] = 1
        n = split(vectors, vc, "|"); for (i = 1; i <= n; i++) isvec[vc[i]] = 1
    }
    # The symbol table with sizes: "N addr size type name".
    $1 == "N" && NF >= 5 && $3 ~ /^[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]$/ && $4 ~ /^[a-zA-Z]$/ {
        name = $5; for (i = 6; i <= NF; i++) name = name " " $i
        sa[name] = hex($2); ss[name] = hex($3)
        # A vector entry: its address names its code, whatever label the
        # disassembly prints there.
        if (name in isvec) vecat[hex($2)] = name
        next
    }
    $1 == "N" { next }
    { sub(/^D /, "") }
    # A label: "20023600 <name>:", every symbol of every executable section.
    /^[0-9a-f]+ <.*>:$/ {
        cur = $0; sub(/^[0-9a-f]+ </, "", cur); sub(/>:$/, "", cur); start[cur] = hex($1); nfn++
        if (hex($1) in vecat) { cur = vecat[hex($1)]; start[cur] = hex($1) }
        next
    }
    /^Disassembly of section/ { prev = ""; next }
    /^ *[0-9a-f]+:[ \t]/ {
        line = $0
        match(line, /^ *[0-9a-f]+:/); s = substr(line, 1, RLENGTH); sub(/:$/, "", s); gsub(/ /, "", s)
        rest = substr(line, RLENGTH + 1); sub(/^[ \t]+/, "", rest)
        # Data words keep their bytes even with --no-show-raw-insn.
        sub(/^([0-9a-f][0-9a-f] )+[ \t]*/, "", rest)
        a = hex(s)
        # A PC-relative load names its literal: "@ 0x...".
        if (match(rest, /@ 0x[0-9a-f]+/)) lit[a] = hex(substr(rest, RSTART + 2, RLENGTH - 2))
        sub(/[ \t]+@ .*$/, "", rest); sub(/[ \t]+<.*$/, "", rest)
        split(rest, w, /[ \t,]+/)
        op[a] = w[1]; txt[a] = rest; fn[a] = cur; a1[a] = w[2]; a2[a] = w[3]; a3[a] = w[4]
        if (prev != "") nxt[prev] = a
        pv[a] = prev; prev = a
        if (w[1] == ".word") { word[a] = hex(w[2]); if (tolower(w[2]) == "0xd000017c") sl[cur]++ }
        next
    }
    END {
        if (nfn == 0) { err("no function parsed in the disassembly (did the llvm-objdump format change?)"); exit 1 }
        # 1. No critical section, no log, no indirect transfer.
        walk(cs_roots, 1)
        nreach = 0
        for (f in rfn) {
            nreach++
            if (f in stop) continue
            if (f in badfn) err("reaches " f)
            if (f in sl) err(sprintf("spinlock 31 address in %s", f))
        }
        for (a in reached) {
            if (fn[a] in stop) continue
            if (op[a] == "cpsid") err("cpsid at " at(a) " (a critical section on core 1?)")
            if (a in ind) err("indirect transfer at " at(a) ": " txt[a] " (not followed; CORE1_INDIRECT)")
        }
        if (bad) exit 1
        printf "check-rp-ram: core 1: %d functions reachable from SysTick and core 1'\''s entry, none masks interrupts, takes spinlock 31, logs or transfers control indirectly\n", nreach
        # 3. The step output: no 64-bit helper, no panic.
        ns = split(step_roots, sr, "|"); present = ""
        for (i = 1; i <= ns; i++) if (sr[i] in start) present = present (present == "" ? "" : "|") sr[i]
        n = split(step_forbid, sf, "|"); for (i = 1; i <= n; i++) stepbad[sf[i]] = 1
        if (present != "") {
            walk(present, 1)
            nstep = 0
            for (f in rfn) {
                nstep++
                if ((f in stepbad) || f ~ /^(core::panicking::|core::option::(unwrap|expect)_failed|core::result::unwrap_failed|core::slice::index::|core::cell::panic_|core::panic::|__rustc::rust_begin_unwind$|rust_begin_unwind$)/)
                    err("the step output (" present ") reaches " f)
            }
            if (bad) exit 1
            printf "check-rp-ram: step output: %d functions reachable from its entry points, no 64-bit division or multiply helper, no panic entry\n", nstep
        }
        # 2. The stack.
        walk(thread_root "|" handler_roots "|" fault_root, 0)
        for (a in reached) if (a in ind) err("indirect transfer at " at(a) ": " txt[a] " (the stack cannot be bounded; CORE1_INDIRECT)")
        maxf = -1
        for (f in rfn) { fr[f] = frame(f); if (fr[f] > maxf) { maxf = fr[f]; maxn = f } }
        for (f in unb) err("SP written in " f " in a way the bound cannot follow:" unb[f])
        dt = deepest(thread_root); dh = deepest(handler_roots); df = deepest(fault_root)
        if (bad) exit 1
        b1 = 8 + dt + 36 + dh + 36
        b = (b1 > df) ? b1 : df
        if (!(stack_sym in ss)) err(stack_sym " not in the symbol table")
        else if (ss[stack_sym] < pad + stack_bytes || ss[stack_sym] > pad + stack_bytes + 32)
            err(sprintf("%s is %d bytes, not the %d-byte pad and the %d-byte stack (core1.rs PAD_BYTES and STACK_BYTES against CORE1_PAD and CORE1_STACK)", stack_sym, ss[stack_sym], pad, stack_bytes))
        if (b > limit) err(sprintf("stack bound %d bytes, above %d (half of the %d-byte stack): the deepest path is%s", b, limit, stack_bytes, (b == df) ? chain(top[fault_root]) : chain(top[handler_roots])))
        if (maxf + 36 > pad) err(sprintf("the largest frame, %d bytes (%s), and an exception frame do not fit in the %d-byte pad below the stack", maxf, maxn, pad))
        if (bad) exit 1
        # What lies below the static (beyond the pad): for the record.
        below = "nothing"; bb = -1
        for (k in sa) if (sa[k] < sa[stack_sym] && sa[k] > bb && ss[k] > 0) { bb = sa[k]; below = k }
        printf "check-rp-ram: core 1 stack: bound %d of %d bytes (limit %d): launch 8 + thread %d + exception 36 + %s %d + fault entry 36 = %d; HardFault from the top %d; largest frame %d (%s), pad %d bytes, below it %s\n", b, stack_bytes, limit, dt, top[handler_roots], dh, b1, df, maxf, maxn, pad, below
    }
' || fail "$ELF: core 1's code takes a critical section, logs, transfers control in a way not followed, or its stack is not bounded within the limit (docs/rp2040.md \"Two cores\")"

# The precise-pio halt's waits (`kiseki_fw_rp::pio_step::Steps::halt`;
# docs/rp2040.md "Precisely timed steps on PIO0"): its reads are valid
# only after `pio_run::HALT_SETTLE`, after the stop and after each
# machine's forced `push`, and a pulse it catches high is held
# `pio_run::HALT_HOLD` more. Each is `cortex_m::asm::delay`, a wait loop
# `subs rN, #1` with `bne` back to it. Checked by position, not by count:
#  * the machine loop is the backward branch (not a wait loop's) whose
#    span holds a wait loop: the settle after each forced `push`;
#  * before it, exactly one wait loop, the settle after the stop (two in a
#    bench image, which has the self-test, `halt_test`: the level check's
#    settle too);
#  * after it, the hold: a wait loop whose register a `movs rN, #0x49`
#    (HALT_HOLD + 1) loads after the machine loop's end;
#  * the settle's count (HALT_SETTLE + 1 = 9) loaded by a `movs` in it.
# With one driven motor the compiler unrolls the machine loop, and only
# then is a halt without one accepted: no span holds a settle, and there
# are exactly the settles before it, the one after the `push` (between it
# and the settle before, the two forced instructions: two stores to one
# register, `SMx_INSTR`) and, last, the hold (its count loaded after the
# settle). How many motors the image drives is the absolute symbol
# `__kiseki_driven_motors`, which fw/kiseki-fw-rp/build.rs (`motor_tables`)
# writes from the table it makes `board::MOTORS` from; without it a
# precise-pio image fails. Not checked in either form: that the FLEVEL
# read comes after the settle that follows the `push`.
# An image with any precise-pio code (a `pio_step` symbol) must have the
# halt: not found (renamed, or inlined despite `#[inline(never)]`) fails.
halt_sym=$("$NM" "$ELF" | awk '$3 ~ /pio_step.*Steps4halt$/ { print $3; exit }')
pio_syms=$("$NM" "$ELF" | awk '$3 ~ /pio_step/ { n++ } END { print n + 0 }')
bench_syms=$("$NM" "$ELF" | awk '$3 ~ /pio_step/ && $3 ~ /halt_test/ { n++ } END { print n + 0 }')
if [ -z "$halt_sym" ]; then
    [ "$pio_syms" -eq 0 ] ||
        fail "$ELF: precise-pio code ($pio_syms pio_step symbols) without pio_step::Steps::halt: its waits cannot be checked (renamed or inlined?)"
else
    before_want=1
    [ "$bench_syms" -eq 0 ] || before_want=2
    driven=$("$NM" "$ELF" | awk '$3 == "__kiseki_driven_motors" && $2 == "A" { print $1 }')
    case $driven in
        *[!0-9a-f]* | "") fail "$ELF: precise-pio code without the absolute symbol __kiseki_driven_motors (fw/kiseki-fw-rp/build.rs motor_tables): how many motors its halt stops is not known" ;;
    esac
    driven=$((0x$driven))
    awk -v sym="$halt_sym" -v before_want="$before_want" -v driven="$driven" '
        function hex(s,   i, v) { v = 0; s = tolower(s); sub(/^0x/, "", s); for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
        $0 ~ "^[0-9a-f]+ <" sym ">:$" { f = 1; next }
        /^[0-9a-f]+ <.*>:$/ { f = 0 }
        !f { next }
        /^ *[0-9a-f]+:[ \t]/ {
            line = $0
            match(line, /^ *[0-9a-f]+:/); at = substr(line, 1, RLENGTH); sub(/:$/, "", at); gsub(/ /, "", at)
            rest = substr(line, RLENGTH + 1); sub(/^[ \t]+/, "", rest)
            split(rest, w, /[ \t,]+/)
            n++; a[n] = hex(at); op[n] = w[1]; r1[n] = w[2]; r2[n] = w[3]; r3[n] = w[4]
        }
        END {
            if (n == 0) { print "check-rp-ram: precise-pio halt: no instruction parsed" > "/dev/stderr"; exit 1 }
            settle = 0; nw = 0; nl = 0
            for (i = 1; i <= n; i++) {
                if (op[i] == "movs" && r2[i] == "#0x9") settle = 1
                if (i < n && op[i] == "subs" && r2[i] == "#0x1" && r3[i] == "" && op[i + 1] == "bne" && hex(r1[i + 1]) == a[i]) {
                    nw++; wa[nw] = a[i]; wr[nw] = r1[i]; wi[nw] = i; iswait[i + 1] = 1
                }
            }
            # Backward branches other than the wait loops: loop spans.
            for (i = 1; i <= n; i++)
                if (op[i] ~ /^b/ && op[i] != "bl" && r1[i] ~ /^0x[0-9a-f]+$/ && hex(r1[i]) <= a[i] && !iswait[i]) { nl++; ls[nl] = hex(r1[i]); le[nl] = a[i] }
            # The machine loop: from the first start to the last end of
            # the spans that hold a wait loop.
            ms = -1; me = -1
            for (k = 1; k <= nl; k++) for (j = 1; j <= nw; j++)
                if (wa[j] > ls[k] && wa[j] < le[k]) {
                    if (ms < 0 || ls[k] < ms) ms = ls[k]
                    if (le[k] > me) me = le[k]
                }
            inner = 0; before = 0; hold = 0
            for (j = 1; j <= nw; j++) {
                if (ms >= 0 && wa[j] > ms && wa[j] < me) inner++
                else if (ms < 0 || wa[j] < ms) before++
                else for (i = 1; i < wi[j]; i++) if (a[i] > me && op[i] == "movs" && r1[i] == wr[j] && r2[i] == "#0x49") hold = 1
            }
            ok = inner >= 1 && before == before_want && hold && settle
            msg = sprintf("precise-pio halt of %d driven motors: %d wait loops: %d before the machine loop (want %d: the settle after the stop%s), %d in it (want at least 1: the settle after each push), the hold after it with count 73 %s; settle count 9 %s", driven, nw, before, before_want, before_want == 2 ? " and the level check" : "", inner, hold ? "found" : "missing", settle ? "loaded" : "missing")
            # One driven motor: no machine loop. The hold is the last wait,
            # the one before it the settle after the push; no span holds
            # another one.
            if (!ok && driven == 1 && nw == before_want + 2) {
                last = 0; unrolled = settle; forced = 0
                for (i = wi[nw - 1]; i < wi[nw]; i++) if (op[i] == "movs" && r1[i] == wr[nw]) last = (r2[i] == "#0x49")
                for (k = 1; k <= nl; k++) for (j = 1; j < nw; j++) if (wa[j] > ls[k] && wa[j] < le[k]) unrolled = 0
                for (i = wi[nw - 2] + 2; i < wi[nw - 1]; i++)
                    if (op[i] == "str" && r2[i] !~ /^\[sp/ && ++stores[r2[i] " " r3[i]] == 2) forced = 1
                if (unrolled && last && forced) {
                    ok = 1
                    msg = sprintf("precise-pio halt of one driven motor (no machine loop): %d wait loops: %d settles, the last after the forced push, then the hold with count 73", nw, nw - 1)
                } else
                    msg = msg sprintf("; as one motor without a machine loop: %s, %s, the two forced instructions %s the settle after the push", unrolled ? "no settle in a loop" : "a settle in a loop or its count missing", last ? "the hold last" : "the hold not last", forced ? "before" : "not before")
            }
            if (!ok) { printf "check-rp-ram: %s\n", msg > "/dev/stderr"; exit 1 }
            printf "check-rp-ram: %s\n", msg
        }
    ' "$dis" || fail "$ELF: the precise-pio halt lacks a settle or its hold (docs/rp2040.md)"
fi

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
    echo "check-rp-ram: no step_wait (no burst output: no motors, or precise-pio): pulse wait not checked"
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
