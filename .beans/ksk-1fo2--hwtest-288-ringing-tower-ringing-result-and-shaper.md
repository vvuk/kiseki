---
# ksk-1fo2
title: 'hwtest 288: Ringing tower, RINGING_RESULT and shaper tower on the Trident (ksk-di85)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T23:44:52Z
updated_at: 2026-12-06T23:44:56Z
parent: ksk-ucrl
blocked_by:
    - ksk-intw
    - ksk-iqfv
    - ksk-bqk5
    - ksk-9bvx
---

Implementation: ksk-di85 (resonance slice 1b; docs/resonance-measurement-proposal.md 2.1, 2.2, 2.4 and "As built: slice 1b"; docs/user/12-macros.md "Ringing tower").

**Closes:** the same as hwtest 287 on the Trident (CoreXY, 3000 mm/s^2): the band speed check passes at the Trident's speeds, frequencies of several bands agree, the shaper tower picks a band, shapers after the job as before. Later the independent check of the accelerometer measurement (slice 4 hwtests).

**Equipment:** Voron Trident (Manta M8P V2.0, EBB36 over CAN), filament loaded, `configs/printers/trident-manta-ebb36.kdl`, kiseki-printer daemon and kiseki-cli, calipers, a phone camera.

**Setup:** homing, Z probe, heaters and continuous motion verified (hwtests 133 to 136); G28 and Z_TILT_ADJUST done. Hand on the power switch.

**Do:**

1. `kiseki-cli print --run RINGING_TOWER V_MIN=60 V_MAX=120 HOTEND=<filament> BED=<filament>` (5 bands: 60, 75, 90, 105, 120 mm/s at 3000 mm/s^2; 40 mm side, 25 mm tall; no warning expected). Note the table.
2. Measure as in hwtest 287 step 2 (from the first crest past the notch; Y on the back and the front wall separately, X on the side walls; record how many ripples were countable per band).
3. `RINGING_RESULT AXIS=X BAND=n N=.. D=.. V_MIN=60 V_MAX=120` and AXIS=Y for at least three bands.
4. `kiseki-cli print --run SHAPER_TOWER FREQ_X=<X> FREQ_Y=<Y> SPEED=120`; cancel a second one in band 3; shapers after both as before.

**Expected:** a finished tower (no abort: no per-move cap below 120 mm/s on the walls); frequencies of different bands within 5 % per axis; a clearly cleanest shaper band; shapers restored. Record numbers and photos under bench-results.
