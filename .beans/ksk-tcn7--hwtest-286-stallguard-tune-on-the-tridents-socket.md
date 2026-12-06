---
# ksk-tcn7
title: 'hwtest 286: STALLGUARD_TUNE on the Trident''s socket-line modules (CoreXY X and Y)'
status: todo
type: task
created_at: 2026-12-06T23:47:15Z
updated_at: 2026-12-06T23:47:15Z
parent: ksk-2l99
blocked_by:
    - ksk-kvoz
    - ksk-5bzs
---

Implementation: ksk-jl3z

**Image:** the config's images: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` (Manta M8P V2.0) and `--device tool` (EBB36); Common setup. Host programs from a main that carries ksk-jl3z.

- [ ] **Closes:** `STALLGUARD_TUNE` on TMC2209 modules on the Manta's socket lines, CoreXY: SG_RESULT (0x41) and TSTEP (0x12) read over the socket line during a move at the homing speed with DIAG armed, `AXIS=X` reading `belt-b` (M1) and `AXIS=Y` reading `belt-a` (M2) while both belt motors turn, readings inside 0..510, no slow or failed reads, the drivers back at their config afterwards (SpreadCycle, 0.85 A), the suggested threshold usable for sensorless homing (hwtest 138); a stall at the X end with Y homed unhomes Y as well.
- **Equipment:** the Trident with `configs/printers/trident-manta-ebb36.kdl` as committed (`threshold=100 current=0.4`), M1-DIAG and M2-DIAG fitted; hand on the power switch.
- **Setup:** daemon running, `kiseki-cli enable`, X and Y unhomed, head moved by hand to the middle (X 150, Y 120 or so). Both DIAG inputs must read inactive at rest (hwtest 137, ksk-pmoc; covered so far only through hwtest 280): otherwise every run is refused ("reads active at standstill"). Baseline before step 1, daemon stopped: `kiseki-device --serial $DEV driver status 0` and `driver status 1` (M1 = belt-b is motor 0, M2 = belt-a is motor 1; `driver read <motor> chopconf` and `gconf`): note CS_ACTUAL, CHOPCONF.vsense and GCONF.en_spreadcycle.
- **Do:**
  0. Console (`kiseki-cli console`): `STALLGUARD_TUNE AXIS=X` (no DISTANCE): refused at once ("X is not homed ... DISTANCE"), nothing moves.
  1. `STALLGUARD_TUNE AXIS=X DISTANCE=-80`: the head moves along X only (Y unchanged by eye: both belts turned together); the reply names `belt-b`, lists 100 or more samples at speed, min/max/mean inside 0..510, some `below speed` reads, no `skipped: the driver bus answered slowly` line, no `DIAG fired` (unless the threshold fires running free: then see hwtest 281 step 6's caution and use a short DISTANCE), a suggestion.
  2. `STALLGUARD_TUNE AXIS=Y DISTANCE=-80`: the same for Y, naming `belt-a`; X unchanged.
  3. After both, daemon stopped: the baseline reads again on motors 0 and 1: the same values as before step 1 (SpreadCycle, run current 0.85 A), no driver error.
  4. Set `threshold=` on both `endstop stall=` lines to the suggestion of steps 1 and 2 (or hwtest 138's result if it has run), reload, home X and Y (`G28 X Y`), then `STALLGUARD_TUNE AXIS=X` (the default: 150 mm toward X min from X 240): runs, X unhomed afterwards, Y still homed (M114's `not homed:` list has X, and Z if not homed, but not Y).
  5. A stall with Y homed (CoreXY: the belt motors also drive Y): `G28 Y`, head by hand or `G1` (after `G28 X`) about 30 mm from X max, then `STALLGUARD_TUNE AXIS=X DISTANCE=60`: the move stops at the X end with the `DIAG fired` line and a `Y also unhomed` line; M114's `not homed:` list has both X and Y.
  6. Abort: `STALLGUARD_TUNE AXIS=X DISTANCE=-150` from X ~200 and `kiseki-cli abort` mid-move (from a second terminal); `kiseki-cli recover`, `kiseki-cli enable`; step 3's reads (daemon stopped in between): settings restored, motors not re-enabled until `enable`.
  7. Note for hwtest 284/285: any tick lateness or link stall reported during steps 1 and 2 (`kiseki-monitor` if running).
- **Expected:** as in each step.

Not run.
