#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Regression guard for the motion tick's code (ksk-t9n3), no hardware needed.
#
# Usage: fw/check-tick-code.sh <ELF> (scripts/check-fw.sh passes the ELF
# of each test config whose `test-build` has `tick-code`, straight after
# building it). In that image, checks by disassembly:
#  * the segment-start and segment-end functions of the motion core
#    (`kiseki_fw_core::motion::start_segment`, `segment_done`, out of line)
#    exist, call no wide-arithmetic helper and stay under an instruction
#    bound;
#  * the motion interrupt (`SysTick`: the fast path with
#    `Evaluator::advance` inlined, the statistics, the guard) and the chore
#    of the tick (`motion::run_chore`, out of line) call no wide-arithmetic
#    helper beyond the allowed ones and stay under a bound.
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
# resolved (rare on v6-M). scripts/check-fw.sh runs it on the SKR images,
# on one EBB36 image with the accelerometer (which has the accelerometer's
# flush wake-up in the tick; the bounds are the SKR's, well above the
# EBB36's counts), on an EBB36 image with no driven motor (below), on
# the STM32F103 images (below, burst and precise-ring) and on the burst
# images with STEP on several ports (the G0 fixture and the SV08 main
# board, below), not on the H7 or RP2040 images.
#
# Updating a bound deliberately: build, run this script, read the counts it
# prints, and change the bound below in the same change that grew the code,
# with the reason in the commit message (and a bench run if the per-tick path
# grew). An allowed helper is added only with the call site named here.
set -eu
if [ $# -ne 1 ]; then
    echo "usage: $0 <ELF> (the image to check; scripts/check-fw.sh passes it)" >&2
    exit 2
fi
ELF=$1
# The LLVM tools: on PATH or the Rust toolchain's own (fw/llvm-tools.sh).
. "$(dirname "$0")/llvm-tools.sh"
OBJDUMP=${OBJDUMP:-$(llvm_tool llvm-objdump)} || exit 1
WIDE='__aeabi_uidiv|__aeabi_uidivmod|__aeabi_idiv|__aeabi_idivmod|__multi3|__aeabi_lmul|__muldi3|__aeabi_uldivmod|__aeabi_ldivmod|__udivti3|__divti3|__umodti3|__modti3|__udivmodti4|__ashlti3|__lshrti3|__ashrti3|__mulodi4|__muloti4'

# name|max lines of code (instructions and literal-pool words)|allowed wide calls (most calls per helper, "" for none).
# A name starting with "~" matches anywhere in the demangled symbol
# (generic methods print as `<Type<..>>::name::<..>`); `*` separates
# parts that must appear in that order (`~GroupMerger<*>::tick_end`).
# segment_done 176 (2026-11-30, review C: the ring length read once for the
# credit kick and the stream end).
CHECKS='kiseki_fw_stm32::motion::run_chore|3200|__aeabi_lmul=9 __aeabi_uldivmod=10
kiseki_fw_core::motion::start_segment|200|
kiseki_fw_core::motion::segment_done|180|
SysTick|3550|__aeabi_uidiv=1
<kiseki_fw_stm32::hal::BoardHal>::emit_pending|700|
~::pulse_run_one::<|70|'
# A precise-ring image (`step-output "precise-ring"`, K-736: it has the
# `precise_ring::RING`): TIM2 is the whole player with
# `RingPlayer::service` inlined (the capped run's return `yield_at` out of
# line, cold, in flash); step_timed_out is the hand-over with
# `Merger::stage` inlined (one entry per motor sample); `Merger::tick_end`
# the merge at the tick's end (out of line by `#[inline(never)]`, in SRAM
# with tick-in-ram); recip_change the reciprocal on a speed change
# (division-free: a table seed, two Newton steps, an exact ceiling). Bounds from
# the first build with about 10 % room (2026-12-14, skr-precise-ring:
# SysTick 2881, TIM2 192, step_timed_out 207, Merger::tick_end 1322,
# recip_change 263); Merger::tick_end 1346 since K-802 (expiry on every
# tick, 2026-12-14).
CHECKS_RING='kiseki_fw_stm32::motion::run_chore|3200|__aeabi_lmul=9 __aeabi_uldivmod=10
kiseki_fw_core::motion::start_segment|200|
kiseki_fw_core::motion::segment_done|180|
SysTick|3200|__aeabi_uidiv=1
TIM2|220|
~::step_timed_out::<|240|
~step_event_ring::Merger<|1460|
kiseki_fw_support::step_interval::recip_change|300|'
# A precise-ring image with motor groups (`motor-groups`, K-809 slice 4:
# it has `motor_group::GroupMerger`): as CHECKS_RING with the group
# merger's merge (`GroupMerger::tick_end`, out of line, in SRAM with
# tick-in-ram) in place of `Merger`'s, under the same bound (slice 1
# measured 1 073 to 1 352 on thumbv6m over the shapes tried).
# step_timed_out has `GroupMerger::stage` inlined and the limit of the
# grouping in force (the merger's table entry of the joined mask) in the
# `Late` check: 250 (2026-12-15, skr-precise-ring-groups after the review
# fix round; 241 with a field load; the plain image's 209), bound 270.
# SysTick 3 029 there (3 051 before the fix round; the plain ring image's
# 3 022), within its shared bound of 3 200 with about 5 % room, under the
# script's usual 10 %: the next addition to the group image's SysTick
# meets it (review note 6).
CHECKS_GROUP_RING='kiseki_fw_stm32::motion::run_chore|3200|__aeabi_lmul=9 __aeabi_uldivmod=10
kiseki_fw_core::motion::start_segment|200|
kiseki_fw_core::motion::segment_done|180|
SysTick|3200|__aeabi_uidiv=1
TIM2|220|
~::step_timed_out::<|270|
~motor_group::GroupMerger<*>::tick_end|1460|
kiseki_fw_support::step_interval::recip_change|300|'
# Since ksk-dhie step 3 the fast path (formerly `Device::fast_path_busy`)
# is inlined into SysTick (in SRAM with tick-in-ram) and the chore of the
# tick is `motion::run_chore` (out of line, flash: H's intake and one
# housekeeping item). SysTick's one __aeabi_uidiv: the entry-lateness
# statistics (`note_tick_entry`, lost ticks when an entry is a whole period
# late or more; rare). run_chore's helpers are H's chore arithmetic
# (thermal, PWM, credits: one chore per tick, not the motion path); before
# step 3 most of them sat in out-of-line callees this script did not scan
# (only SysTick's one __aeabi_uldivmod was seen), so the counts are not a
# regression in themselves; the chore cost is measured on hardware.
# SysTick 3,249 -> 3,389 in step 3's fix round was not all on rarely taken
# paths: the refusal path and `force_safe_levels` are rare, but M's
# `publish_summary` runs once per forwarded command it applies (bounded by
# CMDS_PER_TICK, on every tick that takes a command in). 3,389 -> 3,338
# (ksk-q35o): the tripped path left SysTick (`tripped_tick`, out of line)
# and the refused-tick latch is out of line (`TickHold::run_held`).
# segment_done 165 -> 175 (step 3): the split ports reach the shared words
# through their own references (`MotionPort`), five more instructions.
# start_segment 146 -> 193 (ksk-afus, 2026-11-29): it takes the staged
# segment first (`MMotor::staged`, a copy instead of the ring pop on the
# boundary tick); the pop moved to `stage_one` (one motor per tick).

# STM32F103 image (thumbv7m, fw/test-configs/zero-toolhead-lis2dw.kdl;
# ksk-ve3r): the Sovol Zero toolhead with its extruder driven (its
# TMC2209's line built since K-639). The cascaded device tick read
# (`TickTimer::now_raw`) is inlined into the tick at opt-level 2, so the
# counts include it. The v7-M has a hardware divide, so no 32-bit division
# helper is allowed in SysTick; run_chore keeps the G0's allowance for H's
# 64-bit arithmetic. 2026-12-08, opt-level 2 (then built as an F103xE):
# SysTick 2221, run_chore 343. 2026-12-09, opt-level s (the F103xB,
# 128 KiB; K-549), extruder unused: SysTick 2055, run_chore 756.
# 2026-12-11 (K-639), extruder driven, opt-level s: SysTick 1993,
# run_chore 761, start_segment 87, segment_done 101, emit_pending 157,
# pulse_run_one 55 (zero-toolhead-lis2dw; 1893 SysTick with both sensors).
CHECKS_F1='kiseki_fw_stm32::motion::run_chore|3200|__aeabi_lmul=9 __aeabi_uldivmod=10
kiseki_fw_core::motion::start_segment|200|
kiseki_fw_core::motion::segment_done|180|
SysTick|3550|
<kiseki_fw_stm32::hal::BoardHal>::emit_pending|700|
~::pulse_run_one::<|70|'

# Burst on several STEP ports (build.rs defines `__kiseki_burst_ports`):
# the several-port slot loop (`step::pulse_run`) is inlined into
# emit_pending, and there is no `pulse_run_one`. emit_pending must call
# nothing (NOCALL below): an out-of-line slot loop, or a counter read or
# wait that became a call, fails. Bounds from the first builds with about
# 10 % room: the STM32G0 fixture fw/test-configs/full/g0-burst-ports.kdl
# (three ports, eight motor slots, three driven) 1 180 (bound 1 300); the
# SV08 main image fw/test-configs/sv08-main.kdl (STM32F103VE, four ports,
# six motors) 1 217 with the three-load counter read in each wait, 859
# with the F103's one-load waits and every port stored by constant index
# (`StepIo::now_short`, `StepIo::EVERY_PORT`; bound 950).
CHECKS_PORTS=$(printf '%s\n' "$CHECKS" | grep -v '^~::pulse_run_one::<' | sed 's/^\(<kiseki_fw_stm32::hal::BoardHal>::emit_pending\)|700|/\1|1300|/')
CHECKS_F1_PORTS=$(printf '%s\n' "$CHECKS_F1" | grep -v '^~::pulse_run_one::<' | sed 's/^\(<kiseki_fw_stm32::hal::BoardHal>::emit_pending\)|700|/\1|950|/')

# An STM32F103 precise-ring image (K-1236; it has `precise_ring::RING`):
# the ring lists above for the v7-M (no 32-bit division helper allowed
# anywhere: the M3 divides in hardware). TIM2 is the player with
# `RingPlayer::service` and the short-counter reads inlined (code in
# flash, no tick-in-ram); step_timed_out the hand-over; the merge
# `Merger::tick_end` (plain) or `GroupMerger::tick_end` (groups). Bounds
# from the SV08 main ring images with about 10 % room (2026-12-21,
# sv08-main-precise-ring / -groups, opt-level 2): SysTick 2 799 / 2 801
# (bound 3 100), TIM2 313 (345), step_timed_out 160 / 172 (180 / 190),
# Merger 1 072 (1 180), GroupMerger 907 (1 000), recip_change 208 (230);
# run_chore 1 251, start_segment 118, segment_done 105 under the F1
# list's bounds. The F103CB fixture (full/f1-precise-ring, opt-level s)
# is smaller in every function (TIM2 192, Merger 398).
CHECKS_F1_RING='kiseki_fw_stm32::motion::run_chore|3200|__aeabi_lmul=9 __aeabi_uldivmod=10
kiseki_fw_core::motion::start_segment|200|
kiseki_fw_core::motion::segment_done|180|
SysTick|3100|
TIM2|345|
~::step_timed_out::<|180|
~step_event_ring::Merger<|1180|
kiseki_fw_support::step_interval::recip_change|230|'
CHECKS_F1_GROUP_RING=$(printf '%s\n' "$CHECKS_F1_RING" | sed 's/^~::step_timed_out::<|180|/~::step_timed_out::<|190|/; s/^~step_event_ring::Merger<|1180|/~motor_group::GroupMerger<*>::tick_end|1000|/')

# An STM32F103 image with no driven motor (its extruder left unused, e.g.
# the logging-on image with both sensors, which has no room for it):
# no segment or step functions; checked are SysTick and the chore.
CHECKS_F1_NO_MOTORS='kiseki_fw_stm32::motion::run_chore|3200|__aeabi_lmul=9 __aeabi_uldivmod=10
SysTick|3550|'

# A G0 image with no driven motor (the F103 images above have their own lists) (every motor unused, e.g. an EBB36 the
# config uses for heaters and fans only; build.rs defines the absolute
# symbol `__kiseki_no_motors`) has no step path: the step functions
# (emit_pending, pulse_run_one, or the timed output's) are not built;
# checked are the tick, its chore and the segment functions. SysTick's
# bound is above the full image's: with the step path gone the compiler
# inlines more (`BoardHal::read_input`, out of line in the full image, is
# no longer a function) (2026-12-08: the SKR image with every motor unused
# 3648, the EBB36 small image 2552; the SKR with its motors 3164); its
# per-tick work is less, not more.
CHECKS_NO_MOTORS='kiseki_fw_stm32::motion::run_chore|3200|__aeabi_lmul=9 __aeabi_uldivmod=10
kiseki_fw_core::motion::start_segment|200|
kiseki_fw_core::motion::segment_done|180|
SysTick|3800|__aeabi_uidiv=1'

NM=${NM:-$(llvm_tool llvm-nm)} || exit 1
# llvm-readobj, not llvm-readelf: the toolchain's llvm-tools ship only the
# former (the ARM attributes print the same).
READOBJ=${READOBJ:-$(llvm_tool llvm-readobj)} || exit 1
dis=$(mktemp)
syms=$(mktemp)
trap 'rm -f "$dis" "$syms"' EXIT
"$OBJDUMP" -d -C --no-show-raw-insn "$ELF" >"$dis"
# Function ranges from the symbol table (locals included: in a
# `tick-in-ram` image the linker's global section markers share the tick
# functions' addresses and would hide their names in objdump's labels).
"$NM" -C -S --defined-only "$ELF" | awk '$3 ~ /^[tT]$/' >"$syms"
if "$READOBJ" -A "$ELF" | grep -A1 'TagName: CPU_arch$' | grep -q 'Description: ARM v7$'; then
  if "$NM" --defined-only "$ELF" | grep -q ' __kiseki_no_motors$'; then
    echo "check-tick-code: STM32F103 (ARMv7-M) image with no driven motor"
    CHECKS=$CHECKS_F1_NO_MOTORS
  elif "$NM" -C --defined-only "$ELF" | grep -q 'kiseki_fw_stm32::precise_ring::RING$'; then
    if "$NM" -C --defined-only "$ELF" | grep -q 'motor_group::GroupMerger<.*>::tick_end'; then
      echo "check-tick-code: STM32F103 (ARMv7-M) precise-ring image with motor groups"
      CHECKS=$CHECKS_F1_GROUP_RING
    else
      echo "check-tick-code: STM32F103 (ARMv7-M) precise-ring image"
      CHECKS=$CHECKS_F1_RING
    fi
  elif "$NM" --defined-only "$ELF" | grep -q ' __kiseki_burst_ports$'; then
    echo "check-tick-code: STM32F103 (ARMv7-M) burst image on several STEP ports"
    CHECKS=$CHECKS_F1_PORTS
    NOCALL='<kiseki_fw_stm32::hal::BoardHal>::emit_pending'
  else
    echo "check-tick-code: STM32F103 (ARMv7-M) image"
    CHECKS=$CHECKS_F1
  fi
elif "$NM" --defined-only "$ELF" | grep -q ' __kiseki_no_motors$'; then
  echo "check-tick-code: image with no driven motor"
  CHECKS=$CHECKS_NO_MOTORS
elif "$NM" --defined-only "$ELF" | grep -q ' __kiseki_burst_ports$'; then
  echo "check-tick-code: burst step output image on several STEP ports"
  CHECKS=$CHECKS_PORTS
  NOCALL='<kiseki_fw_stm32::hal::BoardHal>::emit_pending'
elif "$NM" -C --defined-only "$ELF" | grep -q 'kiseki_fw_stm32::precise_ring::RING$'; then
  if "$NM" -C --defined-only "$ELF" | grep -q 'motor_group::GroupMerger<.*>::tick_end'; then
    echo "check-tick-code: precise-ring step output image with motor groups"
    CHECKS=$CHECKS_GROUP_RING
  else
    echo "check-tick-code: precise-ring step output image"
    CHECKS=$CHECKS_RING
  fi
fi
fail=0
NOCALL=${NOCALL:-}
echo "$CHECKS" | while IFS='|' read -r name max allow; do
  range=$(awk -v f="$name" '{
      s=$0; sub(/^[0-9a-f]+ [0-9a-f]+ [tT] /,"",s);
      if (substr(f,1,1) == "~") {
        # parts separated by "*", each found after the one before
        n = split(substr(f,2), parts, "*"); rest = s; p = 1;
        for (k = 1; k <= n; k++) {
          at = index(rest, parts[k]);
          if (at == 0) { p = 0; break }
          rest = substr(rest, at + length(parts[k]));
        }
      }
      else p = (s == f || index(s, f "::<") == 1 || index(s, f "<") == 1);
      if (p) { print $1, $2; exit } }' "$syms")
  if [ -z "$range" ]; then
    echo "check-tick-code: $name not found (inlined or renamed?)"; exit 1
  fi
  start=$((0x${range% *} & ~1))
  end=$((start + 0x${range#* }))
  body=$(awk -v a="$start" -v b="$end" '
    /^ *[0-9a-f]+:/ { x=$1; sub(/:$/,"",x); v=0;
      for (i=1;i<=length(x);i++) v = v*16 + index("0123456789abcdef", substr(x,i,1)) - 1;
      if (v >= a && v < b) print }' "$dis")
  n=$(printf '%s\n' "$body" | grep -c . || true)
  if [ "$n" -eq 0 ]; then
    echo "check-tick-code: $name not found (inlined or renamed?)"; exit 1
  fi
  # A call from SRAM code goes through a long-branch thunk named after
  # its target: counted as the target.
  calls=$(printf '%s\n' "$body" | grep -E '\bblx?\b' | sed 's/__Thumbv6MABSLongThunk_//' | grep -oE "<($WIDE)>" | tr -d '<>' | sort | uniq -c | awk '{print $2"="$1}' | tr '\n' ' ' | sed 's/ $//')
  echo "check-tick-code: $name: $n instructions (bound $max), wide calls: ${calls:-none} (allowed: ${allow:-none})"
  if [ "$n" -gt "$max" ]; then
    echo "check-tick-code: FAIL $name over its bound"; exit 1
  fi
  if [ "$name" = "$NOCALL" ]; then
    any=$(printf '%s\n' "$body" | grep -cE '\sblx?\s' || true)
    echo "check-tick-code: $name: $any calls (none allowed: the slot loop inlined)"
    if [ "$any" -ne 0 ]; then
      echo "check-tick-code: FAIL $name calls a function"; exit 1
    fi
  fi
  # Allowed counts are maxima: fewer calls (an image with less
  # instrumentation, e.g. `bench-lean`) pass; a helper not listed, or
  # more calls of one than allowed, fail.
  over=$(awk -v got="$calls" -v ok="$allow" 'BEGIN {
      n = split(ok, a, " "); for (i = 1; i <= n; i++) { split(a[i], kv, "="); lim[kv[1]] = kv[2] }
      n = split(got, g, " ");
      for (i = 1; i <= n; i++) { split(g[i], kv, "=");
        if (!(kv[1] in lim) || kv[2] + 0 > lim[kv[1]] + 0) printf "%s ", g[i] } }')
  if [ -n "$over" ]; then
    echo "check-tick-code: FAIL $name wide-arithmetic calls above the allowed maxima: $over"; exit 1
  fi
done || fail=1
exit $fail
