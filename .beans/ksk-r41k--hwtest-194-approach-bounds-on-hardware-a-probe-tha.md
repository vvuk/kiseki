---
# ksk-r41k
title: "hwtest 194: Approach bounds on hardware: a probe that does not see the bed (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 194 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 194" or "#194" mean this bean).

Implementation: ksk-qp36, ksk-k3gr

- [ ] **Closes:** the ksk-qp36 checks (`docs/eddy-probe.md`, "Approach
  bounds"): implausible start refused, the optional unhomed bound
  `home-max-approach` (no config sets it since ksk-k3gr, the default is the
  Z travel; for part (b) add `home-max-approach 10` to a copy of
  `ender3-skr-mini-eddy.kdl`, the EXP1 config that had it is gone, 2026-12-03), the range
  entry stop of the continuous far move, the in-range progress check. Before the
  first real Z homing (98). After 191 (direction and rotation distance
  are preconditions).
- **Equipment:** calibrated probe (96), a feeler gauge, a ruler, hand on
  the power switch for every approach.
- **Do:** one daemon session (Z session rule), X/Y homed; in
  `kiseki-cli console` (type these lines, do not pipe them: a piped console script stops at the first refusal, and this test expects refusals):
  (a) Plausibility: compare the free-air frequency from 190 with the
  calibration's `f_lo`, `f_hi` (the calibration file): it must lie within
  one span below `f_lo`. Then, on a **copy** of the calibration file
  (`calibration` pointing at it), multiply every frequency (`f_lo`,
  `f_hi`, the points) by 1.33 and keep its `settings` line unchanged
  (changing `reference-clock` in the config would only trip the
  settings check, "made with other chip settings", not the plausibility
  check), `kiseki-cli reload` (the changed config ends the session and
  brings it up again: Z releases, carriage supported first; `enable`)
  and `home z`: refused before any motion
  with "plausible" in the message; restore the calibration.
  (b) No metal / coil lifted: the nozzle about 12 mm above the bed (193's
  force-moves, then `eddy abort`; above the config's explicit
  10 mm bound on purpose, so the bound ends the approach before the bed;
  without that line the approach would run the Z travel, the accepted
  trade-off); lift the coil off its mount and hold it in free air, `home z`.
  (c) Coil lifted mid-approach: `recover`, raise the nozzle to about 8 mm
  (the fault left it about 2 mm up), coil on its mount, `home z`; once
  the continuous move has stopped at about 4 mm and the short steps run,
  pull the coil up away from the bed by hand.
  (d) Normal: `recover`, raise to about 8 mm, coil back, `home z`. End
  with the carriage supported.
- **Expected:** (a) the free-air frequency inside the span (else report
  the numbers: the span rule needs changing); the scaled file refused
  with nothing moved. (b) Z travels exactly 10 mm (measure) and stops
  about 2 mm above the bed; the machine faults with "did not see the bed within the unhomed approach
  bound 10.0 mm (`home-max-approach`)", in one continuous move; Z stays
  energised (faulted-release "off"). (c) Z stops within one step of the
  pull, faults with "then far"; nothing reaches the bed. (d) Z homes: one
  smooth move from 8 mm down to about 4 mm (a short stop there), then
  three or four short steps (2/3 mm in the last 4 mm) with a short pause
  between them (audible); record the approach time from 8 mm (about 2.5
  s expected at 3 mm/s; report it). After a fault, `recover` and `home z`
  again works from where Z stopped (no raise needed; ksk-k3gr).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
