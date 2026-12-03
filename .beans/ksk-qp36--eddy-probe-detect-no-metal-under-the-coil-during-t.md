---
# ksk-qp36
title: 'Eddy probe: detect no metal under the coil during the approach'
status: completed
type: feature
priority: normal
created_at: 2026-11-28T03:01:16Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

Deferred from the ksk-g84e fix round. With no metal under the coil (wrong xy-position/offset, sheet removed, coil fallen off) probe homing never triggers and the nozzle is driven into the bed until the approach bound (travel + 2 x retract) ends it; the machine then faults (no retry). Cheap mitigation: stream during the approach and require the probe frequency to change by a minimum (from the calibration's slope) over the first N mm, else stop early. Needs the stream on during a triggered move (host CPU and link budget) and a threshold that a real coil far from the bed still passes (amplitude-high 'far' samples have no value). docs/eddy-probe.md 'No metal under the coil'.



Delta review addition: a far-run check. Every sample during the approach being amplitude-high (far) for more than N mm of travel after the start is suspicious (too much drive current, another sheet, hot bed, moved coil can keep AHE set down to the bed). With the stream on during the approach, stop when far persists past (start Z - expected far region) or past N mm. Partly covered now when Z is homed (approach floor trigger - 1.5 mm, min 0.3 mm); the unhomed case still runs the full bound.


## Summary of Changes

Built 2026-12-01 on branch `eddyprep` (host only; no wire, fw-core or firmware change):
- Start plausibility: probe Z homing refuses a start reading more than one calibrated span outside the calibration frequency range (`plausible_start`), before any motion; far is accepted.
- Stepped approach: triggered steps of at most 1 mm (and half the trigger height), a 20 ms stationary reading between steps; once in range each step must lower the height by at least half the step and never return to far (`approach_progress`), else stop and fault. A stalled host leaves at most one step on the device.
- `home-max-approach` (probe config, default 10 mm, PROPOSED): the unhomed approach bound instead of the axis travel; faults with a message naming the causes.
- Simulator faults `SimProbeFault::Far` and `NoMetal`; tests: no metal (always far) stops after 10 mm, valid free-air readings stop after 10 mm, implausible start (16 MHz CLKIN under a 12 MHz config) refused, stuck in range stops after one step, frozen mid-approach at 3.2 mm stops at 2.0 mm, coil lifted mid-approach stops within one step; existing mid-approach device-stop tests now inject while a step moves.
- Docs: `docs/eddy-probe.md` "Approach bounds" (hazard, mechanism, bound table; device vs host argument), config, host-architecture, user guide pages 05, 06, 08; decisions rows; hardware tests 190-194.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 091 (ksk-mvdz, todo)
- hwtest 092 (ksk-gnmt, todo)
- hwtest 093 (ksk-qu1c, todo)
- hwtest 094 (ksk-poe0, todo)
- hwtest 095 (ksk-kkee, todo)
- hwtest 096 (ksk-p9zv, completed)
- hwtest 097 (ksk-7a2b, todo)
- hwtest 099 (ksk-0pno, todo)
- hwtest 100 (ksk-t3es, todo)
- hwtest 101 (ksk-3o98, todo)
- hwtest 102 (ksk-7tiz, todo)
- hwtest 103 (ksk-v30n, todo)
- hwtest 105 (ksk-f53i, todo)
- hwtest 190 (ksk-o1yy, todo)
- hwtest 192 (ksk-hcwm, todo)
- hwtest 193 (ksk-cwj1, completed)
- hwtest 194 (ksk-r41k, todo)
- hwtest 195 (ksk-09w7, todo)
