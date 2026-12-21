#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Self-test of fw/check-rp-ram.sh (K-1024): feeds it doctored tool output
# through its READOBJ/NM/OBJDUMP overrides: one clean image that must pass
# and one case per way the guard is there to catch (a function in flash, a
# static in flash, a static in an orphan section, a branch or a function
# pointer from the SRAM image into flash, a non-empty `.rodata`, a stack
# too small) plus the two ways it could go blind (an empty disassembly,
# one in a format it does not parse), which must fail; and the step pulse
# wait of an image with motors, right and changed ten ways (among them
# three ways of a count the check cannot establish); and core 1's code
# (SysTick and `core1_main`), clean, reaching a `cpsid`, the spinlock 31
# address, the critical-section acquire, the logger or an indirect call,
# a `cpsid` behind the panic entry (allowed), and core 1's entry missing;
# the walk's blind spots: a branch into the middle of another function,
# the bytes after a return and after a call that never returns (not code),
# the instruction after a call that returns, `bx rN`, `mov pc`, `add pc`,
# jump tables (allowed, and walked whole; through a stack spill; refused
# when the transfer does not come from a load through the PC-relative
# base: four ways), code in another section, a
# branch to nothing disassembled, HardFault's listed branch to its
# handler, the same through another literal, and another one; and core
# 1's stack bound: clean, over the limit (by a literal, in the HardFault
# and the panic paths), the maximum over paths (the deepest of three
# callees, DefaultHandler deeper than SysTick, from its vector entry),
# two pushes on two paths of one function, a push of a register range,
# a frame larger than the pad, SP written in ways it cannot follow or
# can (back to the frame pointer), recursion, `core1_startup` or the
# DefaultHandler symbol missing, and the stack static without its pad;
# and the precise-pio step output, clean, reaching a 64-bit division, a
# 64-bit multiply, a panic and an unwrap failure; and the precise-pio
# halt's waits, as built (printer and bench image), each removed, the
# hold's count wrong, the settle after the push moved before the machine
# loop, the same for one driven motor (no machine loop), that form in an
# image that drives more, and precise-pio code without the halt symbol or
# without the count of driven motors.
# Run by scripts/check-fw.sh with its fixed steps.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The fake llvm-readobj: --arch-specific prints the CPU architecture, -S
# the section table from $tmp/sections.
cat >"$tmp/readobj" <<EOF
#!/bin/sh
case "\$1" in
    --arch-specific) printf '  TagName: CPU_arch\n  Description: ARM v6-M\n' ;;
    *) cat "$tmp/sections" ;;
esac
EOF
printf '#!/bin/sh\nif [ "$1" = -S ]; then cat "%s/nm-sized"; else cat "%s/nm"; fi\n' "$tmp" "$tmp" >"$tmp/nm-tool"
printf '#!/bin/sh\ncat "%s/dis"\n' "$tmp" >"$tmp/objdump"
chmod +x "$tmp/readobj" "$tmp/nm-tool" "$tmp/objdump"
: >"$tmp/elf"

# section NAME ADDRESS SIZE
section() { printf '  Name: %s (1)\n  Address: %s\n  Size: %s\n' "$1" "$2" "$3"; }
good_sections() {
    section .boot2 0x10000000 256
    section .text 0x10000100 84
    section .rodata 0x10000200 0
    section .kiseki_ram 0x20023500 4096
}
good_nm() {
    cat <<'EOF'
10000100 T Reset
10000140 T __wrap___pre_init
10000000 R embassy_rp::BOOT2
20023500 A __kiseki_ram_start
20024500 A __kiseki_ram_end
20023500 A _stack_start
20000000 A _stack_end
20023600 T HardFault
20023620 T DefaultHandler
20023640 T SysTick
20023660 t kiseki_fw_rp::main
EOF
}
# The SRAM image's code, up to core 1's entry `core1_main` (last), whose
# body the core 1 cases extend before its idle loop (c1_tail).
# DefaultHandler's vector entry is cortex-m-rt's trampoline, labelled by
# another symbol at its address (PendSV here, `__kiseki_ram_start` in
# the real images), which calls this crate's handler.
dis_head() {
    cat <<'EOF'
20023600 <HardFault>:
 20023600:      	bl	0x20023660 <kiseki_fw_rp::main>
 20023604:      	b.n	0x20023640 <SysTick>
 20023608:      	.word	0x20023661
20023620 <PendSV>:
 20023620:      	push	{r7, lr}
 20023622:      	bl	0x20023630 <kiseki_fw_rp::panic::__cortex_m_rt_DefaultHandler>
20023630 <kiseki_fw_rp::panic::__cortex_m_rt_DefaultHandler>:
 20023630:      	push	{r7, lr}
 20023632:      	b.n	0x20023632 <kiseki_fw_rp::panic::__cortex_m_rt_DefaultHandler+0x2>
20023640 <SysTick>:
 20023640:      	push	{r4, r5, r6, r7, lr}
 20023642:      	sub	sp, #0x10
 20023644:      	bl	0x20023680 <kiseki_fw_rp::motion::tick>
 20023648:      	add	sp, #0x10
 2002364a:      	pop	{r4, r5, r6, r7, pc}
20023660 <kiseki_fw_rp::main>:
 20023660:      	bx	lr
20023680 <kiseki_fw_rp::motion::tick>:
 20023680:      	bx	lr
20023690 <embassy_rp::multicore::spawn_core1::core1_startup::<kiseki_fw_rp::core1::launch::{closure#0}>>:
 20023690:      	push	{r7, lr}
 20023692:      	bl	0x200236a0 <kiseki_fw_rp::core1::core1_main>
200236a0 <kiseki_fw_rp::core1::core1_main>:
 200236a0:      	bl	0x20023680 <kiseki_fw_rp::motion::tick>
EOF
}
c1_tail() {
    printf ' 200236f0:      \twfi\n'
    printf ' 200236f2:      \tb.n\t0x200236f0 <kiseki_fw_rp::core1::core1_main+0x50>\n'
}
good_dis() { dis_head; c1_tail; }
# core1_main extended by the lines on stdin, then the functions FUNCS
# prints after it.
c1() { dis_head; cat; c1_tail; ${FUNCS:-:}; }
f_cs() { printf '20023b00 <_critical_section_1_0_acquire>:\n 20023b00:      \tbx\tlr\n'; }
f_log() { printf '20023b00 <_defmt_acquire>:\n 20023b00:      \tbx\tlr\n'; }
dis_c1_cpsid() { printf ' 200236a4:      \tcpsid\ti\n' | c1; }
dis_c1_lock() { dis_c1_lock_lines | c1; }
dis_c1_lock_lines() {
    printf ' 200236a4:      \tldr\tr0, [pc, #0x0]        @ 0x200236a8 <kiseki_fw_rp::core1::core1_main+0x8>\n'
    printf ' 200236a6:      \tb.n\t0x200236f0 <kiseki_fw_rp::core1::core1_main+0x50>\n'
    printf ' 200236a8: 7c 01 00 d0  \t.word\t0xd000017c\n'
}
dis_c1_cs() { printf ' 200236a4:      \tbl\t0x20023b00 <_critical_section_1_0_acquire>\n' | FUNCS=f_cs c1; }
dis_c1_log() { printf ' 200236a4:      \tbl\t0x20023b00 <_defmt_acquire>\n' | FUNCS=f_log c1; }
dis_c1_indirect() { printf ' 200236a4:      \tblx\tr3\n' | c1; }
f_panic() {
    printf '20023b00 <core::panicking::panic_fmt>:\n 20023b00:      \tcpsid\ti\n'
    printf ' 20023b02:      \tb.n\t0x20023b02 <core::panicking::panic_fmt+0x2>\n'
}
dis_c1_panic() { printf ' 200236a4:      \tbne\t0x20023b00 <core::panicking::panic_fmt>\n' | FUNCS=f_panic c1; }
dis_c1_missing() { good_dis | sed 's/core1::core1_main/core1::other/'; }
# A branch into the middle of another function (a shared tail): that
# function is walked from there, and its cpsid is found.
f_poll() {
    printf '20023b00 <kiseki_fw_rp::usb_link::poll>:\n 20023b00:      \tbx\tlr\n'
    printf ' 20023b02:      \tcpsid\ti\n 20023b04:      \tbx\tlr\n'
}
dis_c1_midfn() { printf ' 200236a4:      \tbl\t0x20023b02 <kiseki_fw_rp::usb_link::poll+0x2>\n' | FUNCS=f_poll c1; }
# Bytes after a return that decode as a branch into that place: not code.
f_pad() {
    printf '20023a00 <kiseki_fw_rp::stepper::step_wait>:\n 20023a00:      \tbx\tlr\n'
    printf ' 20023a02:      \tbmi\t0x20023b02 <kiseki_fw_rp::usb_link::poll+0x2>\n'
    f_poll
}
dis_c1_padding() { printf ' 200236a4:      \tbl\t0x20023a00 <kiseki_fw_rp::stepper::step_wait>\n' | FUNCS=f_pad c1; }
# Bytes after a call to a function that never returns: not code.
f_noret() {
    printf '20023a00 <core::panicking::panic_bounds_check>:\n'
    printf ' 20023a00:      \tb.n\t0x20023a00 <core::panicking::panic_bounds_check>\n'
    f_cs
}
dis_c1_noreturn() { dis_c1_noreturn_lines | FUNCS=f_noret c1; }
dis_c1_noreturn_lines() {
    printf ' 200236a4:      \tbne\t0x200236ac <kiseki_fw_rp::core1::core1_main+0xc>\n'
    printf ' 200236a6:      \tbl\t0x20023a00 <core::panicking::panic_bounds_check>\n'
    printf ' 200236aa:      \tbl\t0x20023b00 <_critical_section_1_0_acquire>\n'
    printf ' 200236ac:      \tnop\n'
}
# The same with a callee that returns: the call after it is reached.
f_ret() { printf '20023a00 <kiseki_fw_rp::motion::step>:\n 20023a00:      \tbx\tlr\n'; f_cs; }
dis_c1_returns() {
    printf ' 200236a6:      \tbl\t0x20023a00 <kiseki_fw_rp::motion::step>\n 200236aa:      \tbl\t0x20023b00 <_critical_section_1_0_acquire>\n' |
        FUNCS=f_ret c1
}
# Indirect tail branches and PC writes.
dis_c1_bx() { printf ' 200236a4:      \tbx\tr1\n' | c1; }
dis_c1_movpc() { printf ' 200236a4:      \tmov\tpc, r1\n' | c1; }
dis_c1_addpc() { printf ' 200236a4:      \tadd\tpc, r0\n' | c1; }
# A jump table (the compiler's: base by adr, a load through it, mov pc):
# the whole function is walked, so a cpsid only its table reaches is
# found.
jt() {
    printf ' 200236a4:      \tlsls\tr0, r1, #0x2\n'
    printf ' 200236a6:      \tadr\tr1, #4 <kiseki_fw_rp::core1::core1_main+0x9>\n'
    printf ' 200236a8:      \tldr\tr0, [r1, r0]\n'
    printf ' 200236aa:      \tmov\tpc, r0\n'
    printf ' 200236ac: b1 36 02 20  \t.word\t0x200236b1\n'
    printf ' 200236b0:      \t%s\n' "$1"
    printf ' 200236b2:      \tb.n\t0x200236f0 <kiseki_fw_rp::core1::core1_main+0x50>\n'
}
dis_c1_jt() { jt nop | c1; }
dis_c1_jt_cpsid() { jt 'cpsid	i' | c1; }
# The same table read through `add rT, pc` and a halfword offset.
dis_c1_jt_add() {
    jt nop | sed 's/adr\tr1, #4 <[^>]*>/add\tr1, pc/; s/ldr\tr0, \[r1, r0\]/ldrh\tr0, [r1, r0]/; s/mov\tpc, r0/add\tpc, r0/' | c1
}
# The table entry spilled to the stack and reloaded before the transfer
# (as the compiler does in SysTick): followed through the slot. SLOT is
# the slot reloaded (0xd8: the entry's).
jt_spill() {
    printf ' 200236a4:      \tadr\tr1, #8 <kiseki_fw_rp::core1::core1_main+0xd>\n'
    printf ' 200236a6:      \tldr\tr1, [r1, r0]\n'
    printf ' 200236a8:      \tstr\tr1, [sp, #0xd8]\n'
    printf ' 200236aa:      \tstr\tr2, [sp, #0xdc]\n'
    printf ' 200236ac:      \tldr\tr0, [sp, #%s]\n' "$1"
    printf ' 200236ae:      \tmov\tpc, r0\n'
    printf ' 200236b0: b5 36 02 20  \t.word\t0x200236b5\n'
    printf ' 200236b4:      \tb.n\t0x200236f0 <kiseki_fw_rp::core1::core1_main+0x50>\n'
}
dis_c1_jt_spill() { jt_spill 0xd8 | c1; }
# Not a table: the reloaded slot is not the entry's, the load goes through
# another register than the base, the transferred register is not the
# loaded one, or the base is overwritten before the load.
dis_c1_jt_other_slot() { jt_spill 0xdc | c1; }
dis_c1_jt_other_base() { jt nop | sed 's/ldr\tr0, \[r1, r0\]/ldr\tr0, [r2, r0]/' | c1; }
dis_c1_jt_not_loaded() { jt nop | sed 's/ldr\tr0, \[r1, r0\]/ldr\tr2, [r1, r0]/' | c1; }
dis_c1_jt_base_written_lines() {
    printf ' 200236a4:      \tadr\tr1, #8 <kiseki_fw_rp::core1::core1_main+0xd>\n'
    printf ' 200236a6:      \tmovs\tr1, #0x40\n'
    printf ' 200236a8:      \tldr\tr0, [r1, r0]\n'
    printf ' 200236aa:      \tmov\tpc, r0\n'
    printf ' 200236ac: b1 36 02 20  \t.word\t0x200236b1\n'
    printf ' 200236b0:      \tnop\n'
    printf ' 200236b2:      \tb.n\t0x200236f0 <kiseki_fw_rp::core1::core1_main+0x50>\n'
}
dis_c1_jt_base_written() { dis_c1_jt_base_written_lines | c1; }
# A function only in another executable section (.data: embassy-rp's
# RAM functions), reached from core 1: walked like the rest.
f_data() {
    printf '\nDisassembly of section .data:\n\n20038200 <embassy_rp::flash::in_ram>:\n'
    printf ' 20038200:      \tcpsid\ti\n 20038202:      \tbx\tlr\n'
}
dis_c1_data() { printf ' 200236a4:      \tbl\t0x20038200 <embassy_rp::flash::in_ram>\n' | FUNCS=f_data c1; }
# A branch to an address nothing disassembles (the ROM).
dis_c1_rom() { printf ' 200236a4:      \tbl\t0x00002400 <x>\n' | c1; }
# HardFault's branch to its Rust handler (CORE1_INDIRECT): followed, and
# that handler's frame counts.
hf() {
    printf '20023600 <HardFault>:\n'
    printf ' 20023600:      \tldr\tr2, [pc, #0x0]        @ 0x20023604 <HardFault+0x4>\n'
    printf ' 20023602:      \t%s\n' "$1"
    printf ' 20023604: 01 3c 02 20  \t.word\t0x20023c01\n'
    printf ' 20023608:      \tb.n\t0x20023640 <SysTick>\n'
}
f_hfe() {
    printf '20023c00 <kiseki_fw_rp::panic::hard_fault_entry>:\n 20023c00:      \tpush\t{r7, lr}\n'
    printf ' 20023c02:      \tsub\tsp, #%s\n' "${HFE_FRAME:-0x20}"
    printf ' 20023c04:      \tb.n\t0x20023c04 <kiseki_fw_rp::panic::hard_fault_entry+0x4>\n'
}
# HardFault replaced by hf (its four lines in dis_head dropped).
dis_hf() { hf "${1:-bx	r2}"; good_dis | sed '1,4d'; f_hfe; }
dis_hf_other() { dis_hf 'bx	r3'; }
# The listed branch, but its literal holds another address.
dis_hf_wrong_literal() { dis_hf | sed 's/\.word\t0x20023c01/.word\t0x20023661/'; }
dis_hf_deep() {
    hf 'bx	r2'
    good_dis | sed '1,4d'
    printf '20023c00 <kiseki_fw_rp::panic::hard_fault_entry>:\n 20023c00:      \tpush\t{r7, lr}\n'
    i=0
    while [ "$i" -lt 9 ]; do
        printf ' %x:      \tsub\tsp, #0x1fc\n' $((0x20023c02 + 2 * i))
        i=$((i + 1))
    done
    printf ' 20023c14:      \tb.n\t0x20023c14 <kiseki_fw_rp::panic::hard_fault_entry+0x14>\n'
}
# The stack: frames, SP writes, recursion (SysTick's frame changed).
dis_st() { good_dis | sed "s/sub\tsp, #0x10/$1/"; }
dis_st_big() { dis_st 'sub	sp, #0x1fc\n 20023643:      \tsub\tsp, #0x1fc'; }
# 4 KiB by a literal: SP plus -4096, the next SP write the release.
dis_st_lit() {
    dis_st "ldr	r6, [pc, #0x0]        @ 0x20023b00 <lit>\\n 20023643:      \\tadd\\tsp, r6"
    printf '20023b00 <lit>:\n 20023b00: %s  \t.word\t%s\n' "$1" "$2"
}
dis_st_literal() { dis_st_lit '00 f0 ff ff' 0xfffff000; }
dis_st_literal_ok() { dis_st_lit '00 fe ff ff' 0xfffffe00; }
dis_st_movsp() { dis_st 'mov	sp, r0'; }
dis_st_unknown_add() { dis_st 'add	sp, r6'; }
# Back to the frame pointer (r7 = sp + 12 after the push): a release when
# it lands at or above the pushed registers.
dis_st_fp() {
    good_dis | sed 's/sub\tsp, #0x10/add\tr7, sp, #0xc/; s/add\tsp, #0x10/subs\tr6, r7, #0x7\n 20023649:      \tsubs\tr6, #0x5\n 2002364b:      \tmov\tsp, r6/'
}
dis_st_fp_bad() {
    good_dis | sed 's/sub\tsp, #0x10/add\tr7, sp, #0xc/; s/add\tsp, #0x10/subs\tr6, r7, #0x20\n 20023649:      \tmov\tsp, r6/'
}
dis_st_recursion() {
    good_dis | sed 's/^ 20023680:      \tbx\tlr/ 20023680:      \tbl\t0x20023640 <SysTick>\n 20023684:      \tbx\tlr/'
}
# A deep panic path: the stack walk does not stop at the panic entry.
f_deep_panic() {
    printf '20023b00 <core::panicking::panic_fmt>:\n 20023b00:      \tpush\t{r7, lr}\n'
    printf ' 20023b02:      \tbl\t0x20023c00 <__rustc::rust_begin_unwind>\n'
    printf '20023c00 <__rustc::rust_begin_unwind>:\n'
    i=0
    while [ "$i" -lt 9 ]; do
        printf ' %x:      \tsub\tsp, #0x1fc\n' $((0x20023c00 + 2 * i))
        i=$((i + 1))
    done
    printf ' 20023c12:      \tudf\t#0xfe\n'
}
dis_st_panic() { printf ' 200236a4:      \tbne\t0x20023b00 <core::panicking::panic_fmt>\n' | FUNCS=f_deep_panic c1; }
dis_no_startup() { good_dis | sed 's/spawn_core1::core1_startup/spawn_core1::other/'; }
# The precise-pio step output's entry point, calling FN (a 64-bit helper
# or a panic entry), or nothing: walked from its own entry.
f_step() {
    printf '20023d00 <<kiseki_fw_rp::pio_step::Steps>::push>:\n'
    if [ -n "${STEP_CALL:-}" ]; then
        printf ' 20023d00:      \tbl\t0x20023e00 <%s>\n' "$STEP_CALL"
    else
        printf ' 20023d00:      \tbl\t0x20023e00 <kiseki_fw_rp::pio_step::other>\n'
    fi
    printf ' 20023d04:      \tbx\tlr\n'
    printf '20023e00 <%s>:\n 20023e00:      \tbx\tlr\n' "${STEP_CALL:-kiseki_fw_rp::pio_step::other}"
}
dis_step() { good_dis; f_step; }
# The symbol table with sizes (`llvm-nm -S`): core 1's stack static.
good_nm_sized() {
    cat <<'EOF'
20023620 0000001c T DefaultHandler
200382c0 00000004 b kiseki_fw_rp::adc::LATEST (.0)
200382e0 00002420 b kiseki_fw_rp::core1::STACK
EOF
}
nm_sized_no_pad() { good_nm_sized | sed 's/00002420/00002020/'; }
nm_sized_no_default() { good_nm_sized | sed '/ DefaultHandler$/d'; }
# The bound is the maximum over paths, not one path. Three callees from
# core1_main, the deepest (84 bytes) between two shallow ones (8): the
# first or the last callee alone gives a thread of 16, not 92.
f_callees() {
    printf '20023a00 <kiseki_fw_rp::motion::a>:\n 20023a00:      \tpush\t{r7, lr}\n 20023a02:      \tpop\t{r7, pc}\n'
    printf '20023a10 <kiseki_fw_rp::motion::b>:\n 20023a10:      \tpush\t{r4, r5, r6, r7, lr}\n'
    printf ' 20023a12:      \tsub\tsp, #0x40\n 20023a14:      \tadd\tsp, #0x40\n 20023a16:      \tpop\t{r4, r5, r6, r7, pc}\n'
    printf '20023a20 <kiseki_fw_rp::motion::c>:\n 20023a20:      \tpush\t{r7, lr}\n 20023a22:      \tpop\t{r7, pc}\n'
}
dis_st_callees() {
    printf ' 200236a4:      \tbl\t0x20023a00 <kiseki_fw_rp::motion::a>\n 200236a8:      \tbl\t0x20023a10 <kiseki_fw_rp::motion::b>\n 200236ac:      \tbl\t0x20023a20 <kiseki_fw_rp::motion::c>\n' |
        FUNCS=f_callees c1
}
# The maximum over handlers: DefaultHandler (trampoline 8, handler 8 +
# 256) deeper than SysTick (36).
dis_st_default_deep() {
    good_dis | sed 's/^ 20023632:      \tb\.n\t0x20023632 <\([^>]*\)>/ 20023632:      \tsub\tsp, #0x100\n 20023634:      \tb.n\t0x20023634 <\1>/'
}
# Two pushes on two paths of one function (tick): both count, 8 + 12.
dis_st_two_pushes() {
    good_dis | sed 's/^ 20023680:      \tbx\tlr/ 20023680:      \tbeq\t0x20023686 <kiseki_fw_rp::motion::tick+0x6>\n 20023682:      \tpush\t{r4, r5}\n 20023684:      \tbx\tlr\n 20023686:      \tpush\t{r4, r5, r6}\n 20023688:      \tbx\tlr/'
}
# A push printed as a register range: fails rather than counting 2.
dis_st_push_range() { good_dis | sed 's/push\t{r4, r5, r6, r7, lr}/push\t{r4-r7, lr}/'; }

failed=0
# case_ NAME EXPECTED-EXIT [PATTERN]: the case is what good_sections,
# good_nm and good_dis print, changed by the functions named in the
# variables SECTIONS, NM and DIS (a function that prints the whole of the
# changed output).
case_() {
    ${C_SECTIONS:-good_sections} >"$tmp/sections"
    ${C_NM:-good_nm} >"$tmp/nm"
    ${C_NM_SIZED:-good_nm_sized} >"$tmp/nm-sized"
    ${C_DIS:-good_dis} >"$tmp/dis"
    rc=0
    READOBJ="$tmp/readobj" NM="$tmp/nm-tool" OBJDUMP="$tmp/objdump" \
        sh "$here/check-rp-ram.sh" "$tmp/elf" >"$tmp/out" 2>&1 || rc=$?
    if [ "$rc" -ne "$2" ] || { [ $# -ge 3 ] && ! grep -q -- "$3" "$tmp/out"; }; then
        echo "check-rp-ram-test: FAIL $1: exit $rc, expected $2${3:+ and '$3'}"
        sed 's/^/    /' "$tmp/out"
        failed=1
    else
        echo "check-rp-ram-test: ok $1 (exit $rc)"
    fi
}

nm_flash_fn() { good_nm; echo '10000200 T rogue_flash_fn'; }
nm_flash_static() { good_nm; echo '10000300 R ROGUE_FLASH_STATIC'; }
nm_orphan() { good_nm; echo '10000400 d rogue_orphan_static'; }
nm_fn_ptr() { good_nm; echo '10000200 T rogue_flash_fn'; }
dis_fn_ptr() { good_dis; echo ' 2002360c:      	.word	0x10000201'; }
dis_flash_branch() { good_dis; echo ' 2002360c:      	bl	0x10000200 <rogue_flash_fn>'; }
sections_rodata() {
    section .boot2 0x10000000 256
    section .text 0x10000100 84
    section .rodata 0x10000200 16
    section .kiseki_ram 0x20023500 4096
}
sections_big_text() {
    section .boot2 0x10000000 256
    section .text 0x10000100 4096
    section .rodata 0x10000200 0
    section .kiseki_ram 0x20023500 4096
}
nm_small_stack() { good_nm | sed 's/^20023500 A _stack_start/20001000 A _stack_start/'; }
dis_empty() { :; }
# Another mnemonic spelling and a changed address column: nothing parses.
dis_other_format() {
    cat <<'EOF'
20023600 <HardFault>:
 0x20023600:      	branch-link	0x20023660 <kiseki_fw_rp::main>
 0x20023608:      	data	0x20023661
EOF
}
dis_no_literal() { printf '20023600 <HardFault>:\n 20023600:      \tbl\t0x20023660 <x>\n'; }
dis_no_branch() { printf '20023600 <HardFault>:\n 20023600:      \t.word\t0x20023661\n'; }

# The step pulse wait (an image with motors): the function first (the
# fake objdump prints the same text for the whole section and for the
# symbol; the wait check stops at its return), its callers after it.
nm_wait() { good_nm; echo '20023700 t kiseki_fw_rp::stepper::step_wait'; }
# wait_fn COUNT LOOP-ADDRESS LOOP-BODY CALLS
wait_fn() {
    printf '20023700 <kiseki_fw_rp::stepper::step_wait>:\n'
    printf ' 20023700:      \tpush\t{r7, lr}\n'
    printf ' 20023702:      \tadd\tr7, sp, #0x0\n'
    printf ' 20023704:      \tmovs\tr0, #%s\n' "$1"
    printf ' 20023706:      \tmov\tr8, r8\n'
    printf ' %s:      \t%s\n' "$2" "$3"
    printf ' %x:      \tbne\t0x%s <kiseki_fw_rp::stepper::step_wait+0x8>\n' $((0x$2 + 2)) "$2"
    printf ' %x:      \tpop\t{r7, pc}\n' $((0x$2 + 4))
    i=0
    while [ "$i" -lt "$4" ]; do
        printf ' 20023800:      \tbl\t0x20023700 <kiseki_fw_rp::stepper::step_wait>\n'
        i=$((i + 1))
    done
    good_dis
}
dis_wait() { wait_fn 0xb 20023708 'subs	r0, #0x1' 3; }
dis_wait_body() { wait_fn 0xb 20023708 'subs	r0, #0x2' 3; }
dis_wait_unaligned() { wait_fn 0xb 2002370a 'subs	r0, #0x1' 3; }
dis_wait_short() { wait_fn 0x5 20023708 'subs	r0, #0x1' 3; }
dis_wait_calls() { wait_fn 0xb 20023708 'subs	r0, #0x1' 2; }
# The branch goes back two instructions (a third one in the loop).
dis_wait_wide() { wait_fn 0xb 20023708 'subs	r0, #0x1' 3 | sed 's/bne\t0x20023708/bne\t0x20023706/'; }
# The generic (not specialised) wait: no movs, the callers pass 2 in r0.
dis_wait_generic() {
    wait_fn 0xb 20023708 'subs	r0, #0x1' 0 | sed 's/movs\tr0, #0xb/nop/'
    i=0
    while [ "$i" -lt 3 ]; do
        printf ' 20023800:      \tmovs\tr0, #0x2\n'
        printf ' 20023802:      \tbl\t0x20023700 <kiseki_fw_rp::stepper::step_wait>\n'
        i=$((i + 1))
    done
}
# The count loaded from a literal pool.
dis_wait_literal() { wait_fn 0xb 20023708 'subs	r0, #0x1' 3 | sed 's/movs\tr0, #0xb/ldr\tr0, [pc, #0x10]/'; }
# 11 loaded, then 9 taken off before the loop: 2 passes.
dis_wait_changed() { wait_fn 0xb 20023708 'subs	r0, #0x1' 3 | sed 's/mov\tr8, r8/subs\tr0, #0x9/'; }
# Two movs: the second, short one counts.
dis_wait_two_movs() { wait_fn 0xb 20023708 'subs	r0, #0x1' 3 | sed 's/mov\tr8, r8/movs\tr0, #0x2/'; }
# A call past the count's movs.
dis_wait_midcall() { dis_wait; printf ' 20023900:      \tbl\t0x20023708 <kiseki_fw_rp::stepper::step_wait+0x8>\n'; }

# The precise-pio halt (`pio_step::Steps::halt`): the settle after the
# stop, the machine loop with the two forced instructions and the settle
# after each push, the hold (count 0x49) after it; a bench image (a
# `halt_test` symbol) has the level check's settle before the machine loop
# too. `__kiseki_driven_motors`: four, or one (nm_halt1).
HALT_SYM=_RNvMs_NtCs1a_12kiseki_fw_rp8pio_stepNtB4_5Steps4halt
nm_halt_uncounted() { good_nm; echo "20024000 t $HALT_SYM"; }
nm_halt() { nm_halt_uncounted; echo '00000004 A __kiseki_driven_motors'; }
nm_halt1() { nm_halt_uncounted; echo '00000001 A __kiseki_driven_motors'; }
nm_bench() { echo '20024400 t _RNvNtNtCs1a_12kiseki_fw_rp8pio_step9halt_test3run'; }
nm_halt_bench() { nm_halt; nm_bench; }
nm_halt1_bench() { nm_halt1; nm_bench; }
nm_pio_no_halt() { good_nm; echo '20024000 t _RNvMs_NtCs1a_12kiseki_fw_rp8pio_stepNtB4_5Steps4push'; }
# halt_wait ADDRESS REGISTER: a wait loop, its count moved in first.
halt_wait() {
    printf ' %x:      \tmov\t%s, r2\n' "$(($1))" "$2"
    printf ' %x:      \tsubs\t%s, #0x1\n' "$(($1 + 2))" "$2"
    printf ' %x:      \tbne\t0x%x <%s+0x0>\n' "$(($1 + 4))" "$(($1 + 2))" "$HALT_SYM"
}
# halt_fn BENCH(0/1) [HOISTED(0/1)]: the function, then the image's other
# code; HOISTED: the settle after the push before the machine loop.
halt_fn() {
    printf '20024000 <%s>:\n' "$HALT_SYM"
    printf ' 20024000:      \tmovs\tr2, #0x9\n'
    halt_wait 0x20024002 r1
    [ "$1" = 0 ] || halt_wait 0x20024008 r1
    [ "${2:-0}" = 0 ] || halt_wait 0x2002400e r0
    printf ' 20024014:      \tstr\tr5, [r3, #0x8]\n'
    printf ' 20024016:      \tstr\tr6, [r3, #0x8]\n'
    [ "${2:-0}" = 1 ] || halt_wait 0x20024018 r0
    printf ' 2002401e:      \tldr\tr0, [r3, #0xc]\n'
    printf ' 20024020:      \tadds\tr4, #0x1\n'
    printf ' 20024022:      \tcmp\tr4, #0x4\n'
    printf ' 20024024:      \tbne\t0x20024014 <%s+0x14>\n' "$HALT_SYM"
    printf ' 20024026:      \tmovs\tr0, #0x49\n'
    printf ' 20024028:      \tsubs\tr0, #0x1\n'
    printf ' 2002402a:      \tbne\t0x20024028 <%s+0x28>\n' "$HALT_SYM"
    printf ' 2002402c:      \tpop\t{r4, pc}\n'
    good_dis
}
# drop ADDRESS: the wait loop whose `subs` is there is none.
drop() { sed "/$1:/s/subs\tr[0-9], #0x1/nop/"; }
STOP_SETTLE=20024004 LEVEL_SETTLE=2002400a PUSH_SETTLE=2002401a HOLD=20024028
short_hold() { sed 's/movs\tr0, #0x49/movs\tr0, #0x9/'; }
dis_halt() { halt_fn 0; }
dis_halt_bench() { halt_fn 1; }
dis_halt_no_stop_settle() { halt_fn 0 | drop $STOP_SETTLE; }
dis_halt_bench_no_stop_settle() { halt_fn 1 | drop $STOP_SETTLE; }
dis_halt_no_push_settle() { halt_fn 0 | drop $PUSH_SETTLE; }
dis_halt_bench_no_push_settle() { halt_fn 1 | drop $PUSH_SETTLE; }
dis_halt_hoisted() { halt_fn 0 1; }
dis_halt_bench_hoisted() { halt_fn 1 1; }
dis_halt_no_hold() { halt_fn 0 | drop $HOLD; }
dis_halt_hold_count() { halt_fn 0 | short_hold; }
# One motor: the machine loop unrolled (its backward branch gone).
halt_one() { halt_fn "$@" | sed '/20024024:/s/bne.*/nop/'; }
dis_halt_one() { halt_one 0; }
dis_halt_one_bench() { halt_one 1; }
dis_halt_one_no_stop_settle() { halt_one 0 | drop $STOP_SETTLE; }
dis_halt_one_no_push_settle() { halt_one 0 | drop $PUSH_SETTLE; }
dis_halt_one_hoisted() { halt_one 0 1; }
dis_halt_one_between() { halt_one 0 | sed '/20024014:/d; s/ 2002401e:.*/&\n 2002401f:      \tstr\tr5, [r3, #0x8]/'; }
dis_halt_one_bench_no_stop_settle() { halt_one 1 | drop $STOP_SETTLE; }
dis_halt_one_bench_no_level_settle() { halt_one 1 | drop $LEVEL_SETTLE; }
dis_halt_one_bench_no_push_settle() { halt_one 1 | drop $PUSH_SETTLE; }
dis_halt_one_bench_hoisted() { halt_one 1 1; }
dis_halt_one_no_hold() { halt_one 0 | drop $HOLD; }
dis_halt_one_hold_count() { halt_one 0 | short_hold; }

case_ 'a clean image' 0 'branches and'
case_ 'core 1 clean' 0 'core 1: 3 functions reachable'
case_ 'core 1 stack clean' 0 'core 1 stack: bound 124 of 8192 bytes'
C_DIS=dis_step case_ 'step output clean' 0 'step output: 2 functions reachable'
STEP_CALL=__aeabi_uldivmod C_DIS=dis_step case_ 'step output reaching a 64-bit division' 1 'reaches __aeabi_uldivmod'
STEP_CALL=__aeabi_lmul C_DIS=dis_step case_ 'step output reaching a 64-bit multiply' 1 'reaches __aeabi_lmul'
STEP_CALL=core::panicking::panic_bounds_check C_DIS=dis_step case_ 'step output reaching a panic' 1 'reaches core::panicking::panic_bounds_check'
STEP_CALL=core::option::unwrap_failed C_DIS=dis_step case_ 'step output reaching an unwrap failure' 1 'reaches core::option::unwrap_failed'
C_DIS=dis_c1_cpsid case_ 'core 1 masks interrupts' 1 'cpsid at 0x200236a4 in kiseki_fw_rp::core1::core1_main'
C_DIS=dis_c1_lock case_ 'core 1 takes spinlock 31' 1 'spinlock 31 address'
C_DIS=dis_c1_cs case_ 'core 1 calls the critical-section acquire' 1 'reaches _critical_section_1_0_acquire'
C_DIS=dis_c1_log case_ 'core 1 logs' 1 'reaches _defmt_acquire'
C_DIS=dis_c1_indirect case_ 'core 1 calls indirectly' 1 'indirect transfer at 0x200236a4'
C_DIS=dis_c1_panic case_ 'a cpsid behind the panic entry on core 1' 0 'core 1: '
C_DIS=dis_c1_missing case_ 'no core 1 entry' 1 'root kiseki_fw_rp::core1::core1_main not found'
C_DIS=dis_c1_midfn case_ 'core 1 branches into the middle of another function' 1 'cpsid at 0x20023b02 in kiseki_fw_rp::usb_link::poll'
C_DIS=dis_c1_padding case_ 'bytes after a return that decode as a branch' 0 'core 1: 4 functions reachable'
C_DIS=dis_c1_noreturn case_ 'bytes after a call that never returns' 0 'core 1: 4 functions reachable'
C_DIS=dis_c1_returns case_ 'the instruction after a call that returns' 1 'reaches _critical_section_1_0_acquire'
C_DIS=dis_c1_bx case_ 'core 1 branches through a register' 1 'indirect transfer at 0x200236a4 in kiseki_fw_rp::core1::core1_main: bx'
C_DIS=dis_c1_movpc case_ 'core 1 writes PC by mov' 1 'indirect transfer at 0x200236a4 in kiseki_fw_rp::core1::core1_main: mov'
C_DIS=dis_c1_addpc case_ 'core 1 writes PC by add' 1 'indirect transfer at 0x200236a4 in kiseki_fw_rp::core1::core1_main: add'
C_DIS=dis_c1_jt case_ 'a jump table on core 1' 0 'core 1 stack: bound'
C_DIS=dis_c1_jt_add case_ 'a halfword jump table on core 1' 0 'core 1 stack: bound'
C_DIS=dis_c1_jt_cpsid case_ 'a cpsid behind a jump table' 1 'cpsid at 0x200236b0'
C_DIS=dis_c1_jt_spill case_ 'a jump table entry spilled to the stack' 0 'core 1 stack: bound'
C_DIS=dis_c1_jt_other_slot case_ 'a transfer reloaded from another stack slot' 1 'indirect transfer at 0x200236ae'
C_DIS=dis_c1_jt_other_base case_ 'a table load not through the base' 1 'indirect transfer at 0x200236aa'
C_DIS=dis_c1_jt_not_loaded case_ 'a transfer not of the loaded register' 1 'indirect transfer at 0x200236aa'
C_DIS=dis_c1_jt_base_written case_ 'a table base overwritten before the load' 1 'indirect transfer at 0x200236aa'
C_DIS=dis_c1_data case_ 'a cpsid in .data reached from core 1' 1 'cpsid at 0x20038200 in embassy_rp::flash::in_ram'
C_DIS=dis_c1_rom case_ 'a branch to where nothing is disassembled' 1 'reaches 0x00002400, where no instruction is disassembled'
C_DIS=dis_hf case_ 'HardFault'"'"'s branch to its handler (allowed)' 0 'HardFault from the top 40'
C_DIS=dis_hf_other case_ 'another indirect branch in HardFault' 1 'the stack cannot be bounded'
C_DIS=dis_hf_wrong_literal case_ 'HardFault'"'"'s listed branch through another literal' 1 'does not branch to kiseki_fw_rp::panic::hard_fault_entry'
C_DIS=dis_hf_deep case_ 'a deep HardFault handler' 1 'stack bound 4580 bytes, above 4096'
C_DIS=dis_st_big case_ 'a frame larger than the pad' 1 'do not fit in the 1024-byte pad'
C_DIS=dis_st_literal case_ 'a 4 KiB frame by a literal' 1 'stack bound 4204 bytes, above 4096'
C_DIS=dis_st_literal_ok case_ 'a 512-byte frame by a literal' 0 'SysTick 532'
C_DIS=dis_st_movsp case_ 'SP written by mov' 1 'SP written in SysTick'
C_DIS=dis_st_unknown_add case_ 'SP plus an unknown register' 1 'SP written in SysTick'
C_DIS=dis_st_fp case_ 'SP back to the frame pointer' 0 'SysTick 20 '
C_DIS=dis_st_fp_bad case_ 'SP below the frame pointer'"'"'s pushes' 1 'SP written in SysTick'
C_DIS=dis_st_callees case_ 'the deepest of three callees' 0 'thread 92 '
C_DIS=dis_st_default_deep case_ 'DefaultHandler deeper than SysTick' 0 'DefaultHandler 272 '
C_NM_SIZED=nm_sized_no_default case_ 'no DefaultHandler symbol' 1 'root DefaultHandler not found'
C_DIS=dis_st_two_pushes case_ 'two pushes on two paths of one function' 0 'SysTick 56 '
C_DIS=dis_st_push_range case_ 'a push of a register range' 1 'register range'
C_DIS=dis_st_recursion case_ 'recursion on core 1' 1 'recursion through'
C_DIS=dis_st_panic case_ 'a deep panic path' 1 'stack bound'
C_DIS=dis_no_startup case_ 'no core1_startup' 1 'root embassy_rp::multicore::spawn_core1::core1_startup not found'
C_NM_SIZED=nm_sized_no_pad case_ 'core 1'"'"'s stack static without the pad' 1 'not the 1024-byte pad and the 8192-byte stack'
C_NM=nm_wait C_DIS=dis_wait case_ 'the step wait loop' 0 'step_wait loop'
C_NM=nm_wait C_DIS=dis_wait_body case_ 'a step wait loop counting by 2' 1 'not subs rN, #0x1'
C_NM=nm_wait C_DIS=dis_wait_unaligned case_ 'an unaligned step wait loop' 1 'not 8-byte aligned'
C_NM=nm_wait C_DIS=dis_wait_short case_ 'a step wait of 5 passes' 1 'below 11 passes'
C_NM=nm_wait C_DIS=dis_wait_calls case_ 'a step wait called twice' 1 'expected at least 3'
C_NM=nm_wait C_DIS=dis_wait_wide case_ 'a step wait loop of three instructions' 1 'not the two instructions'
C_NM=nm_wait C_DIS=dis_wait_generic case_ 'a generic step wait, callers pass 2' 1 'count not established: no movs'
C_NM=nm_wait C_DIS=dis_wait_literal case_ 'a step wait count from a literal pool' 1 'count not established: "ldr'
C_NM=nm_wait C_DIS=dis_wait_changed case_ 'a step wait count of 11 less 9' 1 'count not established: "subs'
C_NM=nm_wait C_DIS=dis_wait_two_movs case_ 'a step wait count loaded twice' 1 'count not established: "movs'
C_NM=nm_wait C_DIS=dis_wait_midcall case_ 'a call past the step wait count' 1 'middle of the function'
C_NM=nm_halt C_DIS=dis_halt case_ 'the precise-pio halt' 0 'halt of 4 driven motors: 3 wait loops: 1 before'
C_NM=nm_halt_bench C_DIS=dis_halt_bench case_ 'the precise-pio halt of a bench image' 0 'halt of 4 driven motors: 4 wait loops: 2 before'
C_NM=nm_halt C_DIS=dis_halt_no_stop_settle case_ 'the halt without the settle after the stop' 1 '0 before the machine loop (want 1'
C_NM=nm_halt_bench C_DIS=dis_halt_bench_no_stop_settle case_ 'a bench halt without the settle after the stop' 1 '1 before the machine loop (want 2'
C_NM=nm_halt C_DIS=dis_halt_no_push_settle case_ 'the halt without the settle after the push' 1 '0 in it'
C_NM=nm_halt_bench C_DIS=dis_halt_bench_no_push_settle case_ 'a bench halt without the settle after the push' 1 '0 in it'
C_NM=nm_halt C_DIS=dis_halt_hoisted case_ 'the settle after the push moved before the machine loop' 1 'halt of 4 driven motors: 3 wait loops.* 0 in it'
C_NM=nm_halt_bench C_DIS=dis_halt_bench_hoisted case_ 'a bench halt with that settle moved' 1 'halt of 4 driven motors: 4 wait loops.* 0 in it'
C_NM=nm_halt C_DIS=dis_halt_no_hold case_ 'the halt without the hold' 1 'count 73 missing'
C_NM=nm_halt C_DIS=dis_halt_hold_count case_ 'the hold with a short count' 1 'count 73 missing'
C_NM=nm_halt1 C_DIS=dis_halt_one case_ 'the halt of one motor' 0 'one driven motor (no machine loop): 3 wait loops: 2 settles'
C_NM=nm_halt1_bench C_DIS=dis_halt_one_bench case_ 'a bench halt of one motor' 0 'one driven motor (no machine loop): 4 wait loops: 3 settles'
C_NM=nm_halt1 C_DIS=dis_halt case_ 'one motor with a machine loop' 0 'halt of 1 driven motors: 3 wait loops: 1 before'
C_NM=nm_halt C_DIS=dis_halt_one case_ 'four motors without a machine loop' 1 'halt of 4 driven motors:.* 0 in it'
C_NM=nm_halt_bench C_DIS=dis_halt_one_bench case_ 'four motors on the bench without a machine loop' 1 'halt of 4 driven motors:.* 0 in it'
C_NM=nm_halt_uncounted C_DIS=dis_halt case_ 'the halt of an unknown number of motors' 1 'without the absolute symbol __kiseki_driven_motors'
C_NM=nm_halt_uncounted C_DIS=dis_halt_one case_ 'no machine loop and an unknown number of motors' 1 'without the absolute symbol __kiseki_driven_motors'
C_NM=nm_halt1 C_DIS=dis_halt_one_no_stop_settle case_ 'one motor without the settle after the stop' 1 'precise-pio halt of 1'
C_NM=nm_halt1 C_DIS=dis_halt_one_no_push_settle case_ 'one motor without the settle after the push' 1 'precise-pio halt of 1'
C_NM=nm_halt1 C_DIS=dis_halt_one_hoisted case_ 'one motor with that settle before the push' 1 'forced instructions not before'
C_NM=nm_halt1 C_DIS=dis_halt_one_between case_ 'one motor with that settle between the forced instructions' 1 'forced instructions not before'
C_NM=nm_halt1 C_DIS=dis_halt_one_no_hold case_ 'one motor without the hold' 1 'precise-pio halt of 1'
C_NM=nm_halt1 C_DIS=dis_halt_one_hold_count case_ 'one motor with a short hold' 1 'the hold not last'
C_NM=nm_halt1_bench C_DIS=dis_halt_one_bench_no_stop_settle case_ 'one motor on the bench without the settle after the stop' 1 'precise-pio halt of 1'
C_NM=nm_halt1_bench C_DIS=dis_halt_one_bench_no_level_settle case_ 'one motor on the bench without the settle of the level check' 1 'precise-pio halt of 1'
C_NM=nm_halt1_bench C_DIS=dis_halt_one_bench_no_push_settle case_ 'one motor on the bench without the settle after the push' 1 'precise-pio halt of 1'
C_NM=nm_halt1_bench C_DIS=dis_halt_one_bench_hoisted case_ 'one motor on the bench with that settle before the push' 1 'forced instructions not before'
C_NM=nm_pio_no_halt case_ 'precise-pio code without the halt symbol' 1 'without pio_step::Steps::halt'
C_NM=nm_flash_fn case_ 'a function in flash' 1 'function rogue_flash_fn at 0x10000200 runs from flash'
C_NM=nm_flash_static case_ 'a static in flash' 1 'data symbol ROGUE_FLASH_STATIC at 10000300 in flash'
C_NM=nm_orphan case_ 'a static in an orphan section in flash' 1 'data symbol rogue_orphan_static at 10000400 in flash'
C_NM=nm_fn_ptr C_DIS=dis_fn_ptr case_ 'a pointer to a flash function in the SRAM image' 1 'holds the address of flash function rogue_flash_fn'
C_NM=nm_fn_ptr C_DIS=dis_flash_branch case_ 'a branch from the SRAM image to flash' 1 'branches to flash'
C_SECTIONS=sections_rodata case_ 'a non-empty .rodata' 1 '.rodata (flash) 16 bytes'
C_SECTIONS=sections_big_text case_ 'a large .text in flash' 1 '.text (flash) 4096 bytes'
C_NM=nm_small_stack case_ 'a stack that is too small' 1 'stack '
C_DIS=dis_empty case_ 'an empty disassembly' 1 'no branch parsed'
C_DIS=dis_other_format case_ 'a disassembly in a format it cannot parse' 1 'no branch parsed'
C_DIS=dis_no_literal case_ 'a disassembly without a literal word' 1 'no literal word parsed'
C_DIS=dis_no_branch case_ 'a disassembly without a branch' 1 'no branch parsed'

exit $failed
