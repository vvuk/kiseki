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
# three ways of a count the check cannot establish). Run by
# scripts/check-fw.sh with its fixed steps.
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
printf '#!/bin/sh\ncat "%s/nm"\n' "$tmp" >"$tmp/nm-tool"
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
good_dis() {
    cat <<'EOF'
20023600 <HardFault>:
 20023600:      	bl	0x20023660 <kiseki_fw_rp::main>
 20023604:      	b.n	0x20023640 <SysTick>
 20023608:      	.word	0x20023661
EOF
}

failed=0
# case_ NAME EXPECTED-EXIT [PATTERN]: the case is what good_sections,
# good_nm and good_dis print, changed by the functions named in the
# variables SECTIONS, NM and DIS (a function that prints the whole of the
# changed output).
case_() {
    ${C_SECTIONS:-good_sections} >"$tmp/sections"
    ${C_NM:-good_nm} >"$tmp/nm"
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

case_ 'a clean image' 0 'branches and'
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
