#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Self-test of fw/check-stack-frames.sh (K-618): feeds it hand-written
# disassemblies through its OBJDUMP/READOBJ/NM overrides and checks which
# pass and which fail, so that a frame it cannot parse, or input it cannot
# make sense of, fails rather than passes. Each case's code gets a fixed
# tail (`Reset`, `HardFault` and 20 small functions: the script refuses a
# disassembly without them), and a symbol table made from its labels (a
# label to the next one; those named in DROP get none). Run by
# scripts/check-fw.sh with its fixed steps.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
printf '#!/bin/sh\ncat "%s/dis"\n' "$tmp" >"$tmp/objdump"
# The warning: a tool's stderr, which --quiet must capture too.
printf '#!/bin/sh\necho "llvm-nm: warning: fake" >&2\ncat "%s/nm"\n' "$tmp" >"$tmp/nm-tool"
printf '#!/bin/sh\necho "  Name: .kiseki_stack (42)"\n' >"$tmp/readobj"
printf '#!/bin/sh\necho "  Name: .data (42)"\n' >"$tmp/readobj-none"
chmod +x "$tmp/objdump" "$tmp/nm-tool" "$tmp/readobj" "$tmp/readobj-none"
{
    printf '08100000 <Reset>:\n 8100000:      \tldr\tr0, [pc, #0x30]         @ 0x8100034 <Reset+0x34>\n 8100002:      \tmsr\tmsp, r0\n 8100004:      \tbx\tlr\n'
    printf '08100100 <HardFault>:\n 8100100:      \tmov\tr0, sp\n 8100102:      \tmov\tsp, r1\n 8100104:      \tbx\tr2\n'
    i=0
    while [ $i -lt 20 ]; do
        printf '%08x <pad::f%d>:\n %x:      \tbx\tlr\n' $((0x08103000 + 16 * i)) $i $((0x08103000 + 16 * i))
        i=$((i + 1))
    done
} >"$tmp/tail"
failed=0

# case_ NAME EXPECTED-EXIT [PATTERN]: the case's disassembly on standard
# input; PATTERN, if given, must be in the output. NOTAIL=1: no tail.
case_() {
    cat >"$tmp/dis"
    [ "${NOTAIL:-0}" = 1 ] || cat "$tmp/tail" >>"$tmp/dis"
    awk -v drop=" ${DROP:-} " '
        function hex(s,   v, i) { s = tolower(s); v = 0
            for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1
            return v }
        /^[0-9a-f]+ <.*>:$/ { if (n) end_[n] = $1; a = $1; nm = $0; sub(/^[0-9a-f]+ </, "", nm); sub(/>:$/, "", nm)
                             if (index(drop, " " nm " ")) next; n++; at[n] = a; name[n] = nm; next }
        /^ *[0-9a-f]+:/ { x = $1; sub(/:$/, "", x); last = x }
        END { for (i = 1; i <= n; i++) {
                  e = (i < n) ? at[i + 1] : sprintf("%08x", hex(last) + 4)
                  printf "%s %08x T %s\n", at[i], hex(e) - hex(at[i]), name[i] } }
    ' "$tmp/dis" >"$tmp/nm"
    # The stack's lowest address (an absolute symbol, no size).
    printf '%s A _stack_end\n' "${STACK_END:-20000000}" >>"$tmp/nm"
    printf '%s A _stack_start\n' "${STACK_START:-20004ff8}" >>"$tmp/nm"
    rc=0
    OBJDUMP="$tmp/objdump" NM="$tmp/nm-tool" READOBJ="${READOBJ_CASE:-$tmp/readobj}" \
        sh "$here/check-stack-frames.sh" image.elf >"$tmp/out" 2>&1 || rc=$?
    if [ "$rc" -ne "$2" ] || { [ $# -ge 3 ] && ! grep -q -- "$3" "$tmp/out"; }; then
        echo "check-stack-frames-test: FAIL $1: exit $rc, expected $2${3:+ and '$3'}"
        sed 's/^/    /' "$tmp/out"
        failed=1
    else
        echo "check-stack-frames-test: ok $1 (exit $rc)"
    fi
}

case_ 'frames within the budget, literal words skipped' 0 '1536  push first, pushes 36, adjustments 1500  a::small' <<'EOF'
08000100 <a::small>:
 8000100:      	push	{r4, r5, r6, r7, lr}
 8000102:      	add	r7, sp, #0xc
 8000104:      	push.w	{r8, r9, r10, r11}
 8000108:      	subw	sp, sp, #0x5dc
 800010c:      	stm.w	sp, {r0, r1}
 8000110:      	ldr	r8, [sp], #4
 8000114:      	addw	sp, sp, #0x5dc
 8000118:      	pop.w	{r8, r9, r10, r11}
 800011c:      	pop	{r4, r5, r6, r7, pc}
 800011e: 00 00 00 20  	.word	0x20000000

08000200 <a::leaf>:
 8000200:      	sub	sp, #0x1c0
 8000202:      	str	r0, [sp]
 8000204:      	add	sp, #0x1c0
 8000206:      	bx	lr

EOF

case_ 'pushes plus adjustment one word over the budget' 1 'a::big: frame 1540 bytes (pushes 4, adjustments 1536) over the budget 1536' <<'EOF'
08000100 <a::big>:
 8000100:      	str	r11, [sp, #-4]!
 8000104:      	sub.w	sp, sp, #0x600
EOF

case_ 'adjustment without a push first, over the leaf budget' 1 'a::leaf: frame 452 bytes with an adjustment not preceded by a push' <<'EOF'
08000200 <a::leaf>:
 8000200:      	sub	sp, #0x1c4
 8000202:      	add	sp, #0x1c4
 8000204:      	bx	lr
EOF

case_ 'adjustment by movw/movt, over the budget' 1 'a::wide: frame 1800 bytes' <<'EOF'
08000100 <a::wide>:
 8000100:      	push	{r7, lr}
 8000102:      	movw	r0, #0x700
 8000106:      	movt	r0, #0x0
 800010a:      	sub.w	sp, sp, r0
EOF

case_ 'adjustment by a literal word, over the budget' 1 'a::lit: frame 4104 bytes' <<'EOF'
08000100 <a::lit>:
 8000100:      	push	{r7, lr}
 8000102:      	ldr	r1, [pc, #0x8]          @ 0x800010c <a::lit+0xc>
 8000104:      	sub	sp, r1
 8000106:      	add	sp, r1
 8000108:      	pop	{r7, pc}
 800010a:      	nop
 800010c: 00 10 00 00  	.word	0x00001000
EOF

case_ 'adjustment by a register of unknown value' 1 'a::dyn: SP written in a way not parsed: 8000104:sub.w sp, sp, r2 (r2 not set by the instructions right before)' <<'EOF'
08000100 <a::dyn>:
 8000100:      	push	{r7, lr}
 8000102:      	mov	r7, sp
 8000104:      	sub.w	sp, sp, r2
EOF

case_ 'mov sp outside the SP-setting entries' 1 'a::switch: SP written in a way not parsed: 8000102:mov sp, r0' <<'EOF'
08000100 <a::switch>:
 8000100:      	push	{r7, lr}
 8000102:      	mov	sp, r0
EOF

case_ 'the large-frame hardware test function is exempt' 1 'FAIL kiseki_fw_stm32::status::stack_overflow_test_large_not: frame 3084' <<'EOF'
0800e220 <kiseki_fw_stm32::status::stack_overflow_test_large>:
 800e220:      	push	{r7, lr}
 800e224:      	subw	sp, sp, #0xc04

0800e300 <kiseki_fw_stm32::status::stack_overflow_test_large_not>:
 800e300:      	push	{r7, lr}
 800e304:      	subw	sp, sp, #0xc04
EOF
grep -q 'stack_overflow_test_large: 3084 bytes, exempt' "$tmp/out" \
    && ! grep -q 'FAIL kiseki_fw_stm32::status::stack_overflow_test_large:' "$tmp/out" \
    || { echo "check-stack-frames-test: FAIL exemption not by exact name"; failed=1; }

# The delta review's cases (K-618): a constant the parser cannot know is
# still in the register must not size a frame.
case_ 'a call between the constant and the adjustment' 1 'a::call_clobber: SP written in a way not parsed' <<'EOF'
08000100 <a::call_clobber>:
 8000100:      	push	{r7, lr}
 8000102:      	movs	r0, #0x8
 8000104:      	bl	0x8000200 <a::f>
 8000108:      	sub.w	sp, sp, r0
EOF

case_ 'a second destination between the constant and the adjustment' 1 'a::ldrd: SP written in a way not parsed' <<'EOF'
08000100 <a::ldrd>:
 8000100:      	push	{r7, lr}
 8000102:      	movs	r1, #0x8
 8000104:      	ldrd	r0, r1, [r2]
 8000108:      	sub.w	sp, sp, r1
EOF

case_ 'a bit-field insert between the constant and the adjustment' 1 'a::bfi: SP written in a way not parsed' <<'EOF'
08000100 <a::bfi>:
 8000100:      	push	{r7, lr}
 8000102:      	movs	r1, #0x8
 8000104:      	bfi	r1, r2, #12, #4
 8000108:      	sub.w	sp, sp, r1
EOF

case_ 'any instruction between the constant and the adjustment' 1 'a::gap: SP written in a way not parsed' <<'EOF'
08000100 <a::gap>:
 8000100:      	push	{r7, lr}
 8000102:      	movw	r0, #0x10
 8000106:      	add	r7, sp, #0x0
 8000108:      	sub	sp, r0
EOF

DROP=some_marker case_ 'a symbol inside a function does not split its frame' 1 'a::big: frame 1888 bytes' <<'EOF'
08000100 <a::big>:
 8000100:      	push	{r4, r5, r6, r7, lr}
 8000102:      	subw	sp, sp, #0x590
08000106 <some_marker>:
 8000106:      	sub	sp, #0x1bc
 8000108:      	str	r0, [sp]
EOF

case_ 'code before the first symbol is checked' 1 'code without a symbol after the start, at 80000f0>: frame 3848 bytes' <<'EOF'
 80000f0:      	push	{r7, lr}
 80000f2:      	subw	sp, sp, #0xf00
08000100 <a::ok>:
 8000100:      	bx	lr
EOF

case_ 'an adjustment after the epilogue takes the leaf budget' 1 'a::paths: frame 1536 bytes with an adjustment not preceded by a push' <<'EOF'
08000100 <a::paths>:
 8000100:      	push	{r7, lr}
 8000102:      	sub	sp, #0x8
 8000104:      	cbz	r0, 0x8000110
 8000106:      	add	sp, #0x8
 8000108:      	pop	{r7, pc}
 8000110:      	add	sp, #0x8
 8000112:      	pop.w	{r7, lr}
 8000116:      	subw	sp, sp, #0x5f0
 800011a:      	str	r0, [sp]
EOF

NOTAIL=1 case_ 'an empty disassembly is refused' 2 'no code seen' <<'EOF'
EOF

NOTAIL=1 case_ 'a disassembly without Reset and HardFault is refused' 2 'no code seen' <<'EOF'
08000100 <a::f>:
 8000100:      	bx	lr
EOF

# --quiet: a pass prints nothing; a failure prints what the plain run
# prints, all on stderr, with the same exit status.
quiet_() {
    rc=0
    OBJDUMP="$tmp/objdump" NM="$tmp/nm-tool" READOBJ="$tmp/readobj" \
        sh "$here/check-stack-frames.sh" --quiet image.elf >"$tmp/quiet-stdout" 2>"$tmp/quiet" || rc=$?
    if [ "$rc" -eq "$2" ] && [ ! -s "$tmp/quiet-stdout" ] && cmp -s "$tmp/quiet" "$3"; then
        echo "check-stack-frames-test: ok $1 (exit $rc)"
    else
        echo "check-stack-frames-test: FAIL $1: exit $rc, expected $2"
        sed 's/^/    /' "$tmp/quiet-stdout" "$tmp/quiet"
        failed=1
    fi
}
case_ 'a passing image' 0 'largest frames' <<'EOF'
08000100 <a::ok>:
 8000100:      	push	{r7, lr}
EOF
quiet_ 'quiet: a pass prints nothing' 0 /dev/null
case_ 'a failing image' 1 'largest frames' <<'EOF'
08000100 <a::big>:
 8000100:      	push	{r7, lr}
 8000102:      	subw	sp, sp, #0xc04
EOF
quiet_ 'quiet: a failure prints the full report' 1 "$tmp/out"
rc=0
OBJDUMP="$tmp/objdump" NM="$tmp/nm-tool" READOBJ="$tmp/readobj" \
    sh "$here/check-stack-frames.sh" --quiet image.elf >&- 2>&- || rc=$?
if [ "$rc" -eq 1 ]; then
    echo "check-stack-frames-test: ok quiet: closed output keeps the exit status"
else
    echo "check-stack-frames-test: FAIL quiet: closed output: exit $rc, expected 1"
    failed=1
fi

# No LLVM tool on PATH and no rustc: exit 3 (cargo fw build names the fix).
mkdir "$tmp/bin"
for t in sh dirname mktemp rm cat awk sort grep; do
    ln -s "$(command -v "$t")" "$tmp/bin/$t"
done
rc=0
PATH="$tmp/bin" "$tmp/bin/sh" "$here/check-stack-frames.sh" image.elf >"$tmp/out" 2>&1 || rc=$?
if [ "$rc" -eq 3 ] && grep -q 'rustup component add llvm-tools' "$tmp/out"; then
    echo "check-stack-frames-test: ok a missing LLVM tool (exit 3)"
else
    echo "check-stack-frames-test: FAIL a missing LLVM tool: exit $rc, expected 3"
    sed 's/^/    /' "$tmp/out"
    failed=1
fi

rc=0
PATH="$tmp/bin" "$tmp/bin/sh" "$here/check-stack-frames.sh" --quiet image.elf >"$tmp/out" 2>&1 || rc=$?
if [ "$rc" -eq 3 ] && grep -q 'rustup component add llvm-tools' "$tmp/out"; then
    echo "check-stack-frames-test: ok quiet: a missing LLVM tool (exit 3)"
else
    echo "check-stack-frames-test: FAIL quiet: a missing LLVM tool: exit $rc, expected 3"
    sed 's/^/    /' "$tmp/out"
    failed=1
fi

READOBJ_CASE="$tmp/readobj-none" case_ 'an image without .kiseki_stack is refused' 2 <<'EOF'
EOF

# The F103xE behind Katapult: the stack below the Katapult slot, no
# .kiseki_stack, `_stack_end` at the start of the SRAM.
printf '#!/bin/sh\nprintf "  Name: .kiseki_bootreq (42)\\n    Type: SHT_NOBITS (0x8)\\n    Address: 0x20004FF8\\n  Section {\\n    Name: .data (7)\\n    Address: 0x20005000\\n"\n' >"$tmp/readobj-split"
chmod +x "$tmp/readobj-split"
READOBJ_CASE="$tmp/readobj-split" case_ 'the stack below the Katapult slot is checked' 1 'a::big: frame 3084 bytes' <<'EOF'
08000100 <a::big>:
 8000100:      	push	{r7, lr}
 8000102:      	subw	sp, sp, #0xc04
EOF
STACK_END=20000100 case_ 'a stack not starting the SRAM is refused' 2 'starting the SRAM' <<'EOF'
EOF
STACK_END=2400000 READOBJ_CASE="$tmp/readobj-split" case_ 'a Katapult image with its stack elsewhere is refused' 2 'starting the SRAM' <<'EOF'
EOF
# An H7 behind Katapult: a request slot, the DTCM stack from 0x2000_0000,
# its top not the slot.
STACK_START=20020000 READOBJ_CASE="$tmp/readobj-split" case_ 'a stack from the SRAM start whose top is not the slot is refused' 2 'starting the SRAM' <<'EOF'
EOF

exit $failed
