---
# ksk-0ctp
title: 'hwtest 146: Bed mesh with the eddy probe by static readings (Ender 3)'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T22:10:41Z
parent: ksk-jnvq
---

Hardware test 146 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 146" or "#146" mean this bean).

Implementation: ksk-lddy

- [ ] **Closes:** the eddy mesh by stationary calibrated readings, sign and
  coil offset included (ksk-lddy).
- **Equipment:** the Ender 3 with the LDC1612 coil, calibrated
  (`kiseki-cli eddy start`/`accept`) at printing temperature; a 1 mm feeler blade, paper;
  a flat steel shim 1 to 2 mm thick (calipered). Operator at the e-stop
  for every move below Z5, as in 145 (in the console a typed `estop`
  halts at once and latches; Ctrl-C aborts the running line and faults the machine; the drivers
  hold only until `faulted-release-timeout`, "off" in this config).
- **Do (first use, in order; stop at the first mismatch):** one daemon
  session (Z session rule: `kiseki-printer --config
  configs/printers/ender3-skr-mini-eddy.kdl` running, these lines in
  `kiseki-cli console`), `enable` first.
  1. *Coil offset, before any mesh.* `home`; `G1 X117.5 Y117.5 Z2.5`
     (the nozzle at the homing point, the coil at that plus `offset`;
     with `offset x=0 y=0` both over the same point); `eddy status` and note the
     height. Lay the shim on the bed directly under the coil (at nozzle
     X/Y plus `offset`); `eddy status` again. Move it to under the nozzle if the
     offset is non-zero; `eddy status` again.
  2. `mesh calibrate`, then `mesh show`, twice; note H and L as in 145.
  3. and 4. Exactly as 145 steps 3 and 4 (Z1, `M114`, 1 mm blade at
     H and at L), with `kiseki-cli status --verbose` for the mesh line
     (motor - logical = mesh x fade, ksk-5mvm): see 145 step 3.
  5. Only then `G1 Z0.2` at H, L and the centre with paper.
- **Expected:** 1. The reading drops by the shim's thickness (+-0.05 mm)
  only with the shim under the coil point; a drop with it under the
  nozzle instead (non-zero offset) means `offset` is wrong. 2. Every
  reading numeric (no FAR, no errors); the two meshes agree within twice
  `sample-tolerance 0.01` (record the worst; if larger, raise
  `sample-tolerance`); range below `max-range`; after `mesh calibrate`
  `M114` shows logical Z2.5 (applying does not change the logical
  position; the motors move by the mesh times the fade there). 3. to 5.
  As 145. A point with no metal under the coil (move the region off the
  sheet in a scratch config) stops the run with "reads far" and applies
  nothing.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.


Note (2026-12-06): after ksk-owpg the measurement runs through Inner::measure_bed (docs/bed-probing-proposal.md); the procedure is unchanged.
