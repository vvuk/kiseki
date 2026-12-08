---
# ksk-7i67
title: 'hwtest 275: Trident: homing current applied and restored on the belt drivers'
status: completed
type: task
priority: normal
created_at: 2026-12-06T07:32:34Z
updated_at: 2026-12-08T03:56:28Z
parent: ksk-2l99
blocked_by:
    - ksk-kd6v
    - ksk-5bzs
---

Implementation: ksk-9dz8

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (Common setup).

- [ ] **Closes:** the homing current (`endstop stall=... current=0.4`) on real TMC2209 modules: both belt motors (M1 = B, M2 = A) run at 0.4 A during an X or Y homing and are back at their run current (0.85 A) afterwards, after a successful homing and after an aborted one.
- **Equipment:** the Trident with `configs/printers/trident-manta-ebb36.kdl` (X/Y `threshold=100 current=0.4`), the threshold already working (hwtest 138); a bench supply with a current display on the motor supply, or a DC clamp meter on it; hand on the power switch.
- **Why not `driver read M 0x10`:** IHOLD_IRUN is write-only (TMC2209 datasheet Rev. 1.09, p. 28), so its value cannot be read back; the host verifies the write by IFCNT. The readable trace of the current is DRV_STATUS.CS_ACTUAL (the current scale in use: IRUN while moving, IHOLD at standstill after TPOWERDOWN), which `kiseki-device driver status M` prints. CS_ACTUAL is a scale, not a current: the current is (CS, CHOPCONF.vsense) with the 0.11 Ohm sense resistor (datasheet Rev. 1.09 section 9, p. 53), and CHOPCONF is readable: `kiseki-device driver read M chopconf`, vsense = bit 17 (0x20000).
- **Expected values** (from `current_setting` / `hold_cs`, hold-fraction 0.5): run 0.85 A = IRUN 14, vsense 0 (0.829 A), hold IHOLD 6 at vsense 0 (0.387 A); homing 0.4 A = IRUN 12, vsense 1 (0.398 A), hold IHOLD 5 at vsense 1 (0.184 A). CS 12 against 14 (or 5 against 6 at standstill) is one or two counts for a factor two in current: always read vsense with it.
- **Do:**
  1. Before any homing, motors enabled at standstill (`kiseki-cli enable`), note the motor-supply current. Stop the daemon and, before the device's host-loss timeout releases the motors (or with them still enabled, if they are), `kiseki-device driver status 0` and `driver status 1`: note CS_ACTUAL (expected 6, the hold scale of 0.85 A), and `driver read 0 chopconf` and `driver read 1 chopconf`: note vsense, bit 17 (expected 0). Start the daemon again, `kiseki-cli enable`.
  2. `kiseki-cli home x`: watch the supply current during the approach (lower than a run-current move of the same speed; compare with `G1 X..` at 40 mm/s before homing), and the knock at the end (softer than at run current).
  3. After the homing, at standstill: supply current back to the value of step 1; stop the daemon and read CS_ACTUAL and CHOPCONF of motors 0 and 1 as in step 1: CS_ACTUAL 6 and vsense 0 as in step 1. CS_ACTUAL 5 with vsense 1 is the 0.4 A hold (not restored); CS_ACTUAL 6 with vsense 1 (the scales back, vsense not: about 0.21 A hold, 0.46 A run) is a failed restore too.
  4. Aborted homing: `kiseki-cli home y` and `kiseki-cli halt` (or Ctrl-C of a `G28` job) mid-approach; `kiseki-cli recover`, `kiseki-cli enable`; step 3 again.
  5. If `kiseki-device` can attach while the motors are still enabled during a move (not with the daemon holding the device), CS_ACTUAL while moving is IRUN: 12 with vsense 1 during the homing approach, 14 with vsense 0 in a print move; otherwise skip.
- **Expected:** the current visibly lower during the approach on both motors, back to the step-1 values after the homing and after the aborted homing; CS_ACTUAL and vsense after equal those before (6, vsense 0); no driver error in `driver status`.

Not run.



## Result 2026-12-06 (bench agent, main 1cba015b, deployed images Manta a01fda16e08d4444 / EBB36 1c5d dff0651322b01d1d, no reflash): NOT RUN, blocked

`kiseki-cli enable` was refused twice, before any motor was energised: `device main: clock model too poor (1.04 ms / 1.11 ms after 3 re-syncs, limit 350µs)`. Bug ksk-23tv. No motion, no homing, no driver reading with the motors enabled. Raw data: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-138.md.

## Result 2026-12-06 (coordinator, main 81afe167): baseline only

Step 1 (released, daemon stopped): M1/M2 CS_ACTUAL 6, CHOPCONF 0x03010005, vsense 0. Steps 2-4 not done: the session ended in the hub reset (ksk-g0ot), during which the homing current restore itself failed on both belt motors (link lost; the machine faulted as designed). Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).

## Result 2026-12-07 19:55 (coordinator, host main b67df8be, firmware 56f5e696 = Manta a01fda16e08d4444, kernel 6.12.25): PASSED (registers)

Config `tune-trident` (the repo config, X/Y `threshold=100 current=0.4`). One run of each step, as the user asked.
- Step 2: `home x` completed (X 240.000).
- Step 3: daemon stopped after the homing: motors 0 and 1 CS_ACTUAL 6, CHOPCONF 0x03010005 (vsense 0), GSTAT 0: run current restored.
- Step 4: `home y`, `kiseki-cli abort` 2 s into the approach: the machine faulted as designed ("homing Y: triggered move failed: aborted; all devices halted"); `recover`, `enable`, daemon stopped: motors 0 and 1 CS_ACTUAL 6, CHOPCONF 0x03010005 (vsense 0), GSTAT 0.
- Not measured: the motor-supply current (no meter used); step 5 skipped (the device cannot be read while the daemon holds it).
- Caveat: step 4 reads after `recover` and `enable`, as the steps say; if bring-up rewrites the run current on recover, this step shows the recovered state, not the restore on the abort path itself.
- "open load true" appeared on one motor at standstill in each reading (motor 0 then motor 1): the open-load flags are only meaningful while moving, so this is not a fault.
Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/104-hw275-homex.txt, 106-hw275-abort.txt.
