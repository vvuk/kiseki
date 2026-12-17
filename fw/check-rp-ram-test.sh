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
# one in a format it does not parse), which must fail. Run by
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

case_ 'a clean image' 0 'branches and'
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
