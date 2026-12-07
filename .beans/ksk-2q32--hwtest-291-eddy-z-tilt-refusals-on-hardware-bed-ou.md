---
# ksk-2q32
title: 'hwtest 291: eddy Z tilt refusals on hardware: bed out of the reading window, coil unplugged mid-run (ksk-61mc)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T22:10:32Z
updated_at: 2026-12-07T02:02:41Z
parent: ksk-jnvq
blocked_by:
    - ksk-oxkf
    - ksk-qu3e
---

Closes: the eddy Z tilt refusal paths on hardware (ksk-61mc, docs/bed-probing-proposal.md 'Behaviour on fault', 'As built (slice b)').
Implementation: ksk-61mc
Equipment: as hwtest 290.
Setup: pivot coordinates in the config measured to within a few mm with the eddy probe (they set the error of the predicted shift); a hand on the power switch or e-stop for steps (2) and (3) (the coil is unplugged while the Z motors are energised).
Do: (1) turn one screw so the bed at its point is beyond what the calibration covers at the scan height (more than `calibrate { height }` - `scan-height` lower than at the homing point, 2 mm with scan-height 3 and height 5; a bed between the config's D and that is read and refused by max-correction instead), G28, Z_TILT_ADJUST. (2) level, tilt by 0.5 mm; set `probing { samples 1; dwell-ms 3000 }` (one 3 s reading per point, so the timing is not tight); start Z_TILT_ADJUST, wait for the line `z-tilt: round 1 corrections: ...`, then for the toolhead to stop over the first point, and unplug the coil during that point's 3 s reading (the pass right after a correction; with a 0.5 mm tilt it is the last pass, and the re-homing follows it within a second or two, so do not unplug late). (3) plug the coil back, recover, G28, tilt by 0.5 mm again, start Z_TILT_ADJUST with the normal `dwell-ms`, and unplug the coil when the line `z-tilt: probe pass 1 (eddy probe): ... -> spread` with a spread within the tolerance appears (the re-homing starts then); to repeat, start again from plugging the coil back in (recover, G28, tilt by 0.5 mm) and unplug a moment later, during the re-homing's approach at the homing point. Pulling the coil leads with the chip still connected makes the coil read far: that is the far move stopped at the floor, and what tests it. Pulling the I2C cable gives a bus error, which is only a refusal with no approach (it does not test the floor).
Expected: (1) refused at that point before any correction, 'above the calibrated range ... outside the eddy reading window: level it by hand first; nothing was corrected, Z stays homed', Z never moved below `scan-height`. (2) refusal naming the probe error, the run's corrections undone, Z stays homed (or unhomed with the corrections listed if the undo failed); no Z motion during the readings. (3) the re-homing is refused or stopped ('levelled (spread ..., corrections ... stay applied), but re-homing Z failed: ...; Z is not homed'), Z unhomed; the toolhead never goes lower than the homed approach floor: the coil at least `home-trigger-height` - 1.5 mm (at least 0.3 mm; 0.5 mm with trigger 2) above the bed at the homing point, less the predicted bed shift's error (at most `max-total-correction x sum |delta w_i|`: about 0.1 mm with the pivots 10 mm off, 0.2 mm with the real Trident's limits; with the pivot coordinates measured to a few mm, a few hundredths to 0.05 mm): check with a feeler gauge where it stopped. It must never drive on toward the bed.
