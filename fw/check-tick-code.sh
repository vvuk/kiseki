#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Regression guard for the motion tick's code (ksk-t9n3), no hardware needed.
#
# In the SKR image (default `cargo build --release`), checks by disassembly:
#  * the segment-start and segment-end functions of the motion core
#    (`kiseki_fw_core::motion::start_segment`, `segment_done`, out of line)
#    exist, call no wide-arithmetic helper and stay under an instruction
#    bound;
#  * the motion interrupt (`SysTick`: the per-tick moving path,
#    `Evaluator::advance` and `load_prepared` are inlined into it) calls no
#    wide-arithmetic helper beyond the allowed ones and stays under a bound.
# Symbols are matched demangled and by path (no hash), so rebuilds with new
# hashes still match.
#
# Updating a bound deliberately: build, run this script, read the counts it
# prints, and change the bound below in the same change that grew the code,
# with the reason in the commit message (and a bench run if the per-tick path
# grew). An allowed helper is added only with the call site named here.
set -eu
ELF=${1:-target/thumbv6m-none-eabi/release/kiseki-fw-stm32}
OBJDUMP=${OBJDUMP:-llvm-objdump}
WIDE='__multi3|__aeabi_lmul|__muldi3|__aeabi_uldivmod|__aeabi_ldivmod|__udivti3|__divti3|__umodti3|__modti3|__udivmodti4|__ashlti3|__lshrti3|__ashrti3|__mulodi4|__muloti4'

# name|max instructions|allowed wide calls (count per helper, "" for none)
CHECKS='kiseki_fw_core::motion::start_segment|160|
kiseki_fw_core::motion::segment_done|200|
SysTick|3800|__aeabi_uldivmod=1'
# SysTick's one __aeabi_uldivmod: the thermal chore (not motion).

dis=$(mktemp)
trap 'rm -f "$dis"' EXIT
"$OBJDUMP" -d -C --no-show-raw-insn "$ELF" >"$dis"
fail=0
echo "$CHECKS" | while IFS='|' read -r name max allow; do
  body=$(awk -v f="$name" '
    /^[0-9a-f]+ <.*>:$/ { s=$0; sub(/^[0-9a-f]+ </,"",s); sub(/>:$/,"",s);
      p = (s == f || index(s, f "::<") == 1 || index(s, f "<") == 1); next }
    p && /^ *[0-9a-f]+:/' "$dis")
  n=$(printf '%s\n' "$body" | grep -c . || true)
  if [ "$n" -eq 0 ]; then
    echo "check-tick-code: $name not found (inlined or renamed?)"; exit 1
  fi
  calls=$(printf '%s\n' "$body" | grep -E '\bbl\b' | grep -oE "<($WIDE)>" | tr -d '<>' | sort | uniq -c | awk '{print $2"="$1}' | tr '\n' ' ' | sed 's/ $//')
  echo "check-tick-code: $name: $n instructions (bound $max), wide calls: ${calls:-none} (allowed: ${allow:-none})"
  if [ "$n" -gt "$max" ]; then
    echo "check-tick-code: FAIL $name over its bound"; exit 1
  fi
  if [ "${calls}" != "${allow}" ]; then
    echo "check-tick-code: FAIL $name wide-arithmetic calls differ from the allowed set"; exit 1
  fi
done || fail=1
exit $fail
