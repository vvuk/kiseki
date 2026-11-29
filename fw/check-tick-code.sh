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
#  * the busy fast path (`Device::fast_path_busy`, out of line: the
#    per-tick moving path with `Evaluator::advance` inlined) and the motion
#    interrupt (`SysTick`: everything else of the tick, the chores) call no
#    wide-arithmetic helper beyond the allowed ones and stay under a bound.
#  * the per-tick callees that stay out of line (`BoardHal::emit_pending`,
#    the step pulse `pulse_run_one`) likewise.
# Symbols are matched demangled and by path (no hash), so rebuilds with new
# hashes still match. "Wide-arithmetic helper" includes the 32-bit division
# helpers (`__aeabi_uidiv` and friends, 40+ cycles on the M0+).
#
# Limits: only the functions listed are scanned, not their callees: a helper
# call moved into some other out-of-line function they call passes unseen
# (re-list a function here when it is split out of the tick). Calls are
# found as `bl`/`blx <symbol>`; a `blx rN` through a register is not
# resolved (rare on v6-M). Only the SKR image is checked, not the EBB36 or
# the H723 images.
#
# Updating a bound deliberately: build, run this script, read the counts it
# prints, and change the bound below in the same change that grew the code,
# with the reason in the commit message (and a bench run if the per-tick path
# grew). An allowed helper is added only with the call site named here.
set -eu
ELF=${1:-target/thumbv6m-none-eabi/release/kiseki-fw-stm32}
OBJDUMP=${OBJDUMP:-llvm-objdump}
WIDE='__aeabi_uidiv|__aeabi_uidivmod|__aeabi_idiv|__aeabi_idivmod|__multi3|__aeabi_lmul|__muldi3|__aeabi_uldivmod|__aeabi_ldivmod|__udivti3|__divti3|__umodti3|__modti3|__udivmodti4|__ashlti3|__lshrti3|__ashrti3|__mulodi4|__muloti4'

# name|max lines of code (instructions and literal-pool words)|allowed wide calls (count per helper, "" for none).
# A name starting with "~" matches anywhere in the demangled symbol
# (generic methods print as `<Type<..>>::name::<..>`).
CHECKS='~>::fast_path_busy::<|1500|
kiseki_fw_core::motion::start_segment|160|
kiseki_fw_core::motion::segment_done|165|
SysTick|3550|__aeabi_uidiv=1 __aeabi_uldivmod=1
<kiseki_fw_stm32::hal::BoardHal>::emit_pending|700|
~::pulse_run_one::<|70|'
# SysTick's one __aeabi_uldivmod: the thermal chore (not motion). Its one
# __aeabi_uidiv: the entry-lateness statistics (`note_tick_entry`, lost
# ticks when an entry is a whole period late or more; rare).

dis=$(mktemp)
trap 'rm -f "$dis"' EXIT
"$OBJDUMP" -d -C --no-show-raw-insn "$ELF" >"$dis"
fail=0
echo "$CHECKS" | while IFS='|' read -r name max allow; do
  body=$(awk -v f="$name" '
    /^[0-9a-f]+ <.*>:$/ { s=$0; sub(/^[0-9a-f]+ </,"",s); sub(/>:$/,"",s);
      if (substr(f,1,1) == "~") p = index(s, substr(f,2)) > 0;
      else p = (s == f || index(s, f "::<") == 1 || index(s, f "<") == 1); next }
    p && /^ *[0-9a-f]+:/' "$dis")
  n=$(printf '%s\n' "$body" | grep -c . || true)
  if [ "$n" -eq 0 ]; then
    echo "check-tick-code: $name not found (inlined or renamed?)"; exit 1
  fi
  calls=$(printf '%s\n' "$body" | grep -E '\bblx?\b' | grep -oE "<($WIDE)>" | tr -d '<>' | sort | uniq -c | awk '{print $2"="$1}' | tr '\n' ' ' | sed 's/ $//')
  echo "check-tick-code: $name: $n instructions (bound $max), wide calls: ${calls:-none} (allowed: ${allow:-none})"
  if [ "$n" -gt "$max" ]; then
    echo "check-tick-code: FAIL $name over its bound"; exit 1
  fi
  if [ "${calls}" != "${allow}" ]; then
    echo "check-tick-code: FAIL $name wide-arithmetic calls differ from the allowed set"; exit 1
  fi
done || fail=1
exit $fail
