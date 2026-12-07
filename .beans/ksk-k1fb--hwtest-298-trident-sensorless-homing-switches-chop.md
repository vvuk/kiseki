---
# ksk-k1fb
title: 'hwtest 298: Trident: sensorless homing switches chopper and current without releasing the belt motors'
status: todo
type: task
priority: normal
created_at: 2026-12-07T06:13:39Z
updated_at: 2026-12-07T08:54:27Z
parent: ksk-2l99
blocked_by:
    - ksk-kd6v
---

Implementation: ksk-k5sd

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (Common setup).

- [ ] **Closes:** the sensorless homing of X and Y (SpreadCycle DIAG steppers, `current=0.4`) switches the chopper and the current with the belt motors kept enabled: no motor release, no gantry jump at the switch or the restore; StallGuard still fires after a switch made without a release; CS_ACTUAL follows the current.
- **Equipment:** the Trident with configs/printers/trident-manta-ebb36.kdl (X/Y `threshold=100 current=0.4`, A/B `driver-mode "spreadcycle"`), the threshold already working (hwtest 138); a dial indicator on the X carriage (or a fine mark on the frame and a magnifier); a logic analyser or scope probe on the ENABLE line of M1 and M2 if reachable (Manta M8P V2.0: driver EN pins), otherwise a hand on the gantry; hand on the power switch.
- **Do:**
    1. Home X and Y. Jog to X 150 Y 150. Note the indicator. With the probe on M1/M2 ENABLE armed (trigger on ENABLE going inactive = high), `kiseki-cli home y` (Y's DIAG stepper belt-a on M2 switches to StealthChop and back; both belt motors change current) and jog back to X 150 Y 150; note the indicator. Repeat five times.
    2. The same with `kiseki-cli home x` five times (X's DIAG stepper belt-b on M1 switches; Y keeps its homed state, read the indicator on Y or with a second mark).
    3. During one homing, watch the gantry at the moment the approach starts (after the switch and the 130 ms settle) and right after the retract (the restore): no jump, no click.
    4. After the homings: `kiseki-device driver status 0` and `1` (daemon stopped, motors still enabled before the host-loss timeout): stealth flag clear (SpreadCycle), CS_ACTUAL 6 with CHOPCONF vsense 0 (`driver read M chopconf`, bit 17) as in hwtest 275 step 3.
    5. StallGuard after the release-free switch: each homing in steps 1-2 must end with one approach (`kiseki-cli home` reports one approach, no "before the move reached its speed"), and the knock at the end is soft (homing current).
- **Expected:** ENABLE of M1/M2 never goes inactive during a homing (no trigger); X reading unchanged within 0.02 mm after each Y homing and the Y homings repeat within 0.02 mm; no jump at the switch or restore; drivers back in SpreadCycle at the run current. A jump that remains (at the knock rather than at the restore) belongs to ksk-k5sd's other candidate (belt wind-up before DIAG): record where it happens.


**Scope note (ksk-cibe):** sensorless homing on Z (a SpreadCycle DIAG stepper and current= on Z) is accepted by the config since ksk-cibe and runs the same retune code (with_stall_drive, set_homing_drive, tmc2209::retune_motor) as X and Y; this test's X/Y result stands for it. The Trident homes Z on its probe, so no Z sensorless homing is run here; a machine that homes Z sensorlessly would repeat step 1 on Z (ENABLE of every Z motor never inactive, bed or gantry does not move at the switch or the restore). Simulator: z_homes_sensorless_with_a_homing_current_and_never_releases_a_z_motor (crates/kiseki-machine/tests/sensorless.rs).
