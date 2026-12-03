---
# ksk-dbrm
title: "hwtest 145: Bed mesh with the switch probe (Trident)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 145 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 145" or "#145" mean this bean).

Implementation: ksk-lddy

- [ ] **Closes:** the bed mesh measurement and Z compensation on a real bed,
  sign and probe offset included (ksk-lddy). The simulator shares the
  host's offset convention, so a sign or offset error is found only here:
  no compensated move goes below Z1 before steps 1 to 4 pass.
- **Equipment:** the Trident with its switch probe on the EBB36, bed at
  printing temperature (heat-soaked 10 min); a 1 mm feeler blade, paper; a
  flat steel block or stack of feeler blades about 2 mm thick, height
  measured with calipers, smaller than the probe's XY offset (the
  Trident's probe is 25 mm behind the nozzle: use about 15 mm square or
  less, so the nozzle is never over the block while the probe is, which
  would put the nozzle onto it). The operator stands at the printer with a hand
  on the e-stop / power switch for every move below Z5 and watches the
  gap. The REPL has no abort command and blocks while a `move` runs:
  Ctrl-C (once, outside a print job) halts every device with the heaters
  off and the motors kept enabled; the power switch or e-stop is the
  fallback.
- **Do (first use, in order; stop at the first mismatch):**
  1. *Probe offset sign, before any mesh.* `home`. Put the block flat on
     the bed with a pen mark on it at bed point B = X150 Y200. `move X150
     Y175 Z10` (nozzle at B minus `probe-offset y=25`: the probe is over
     B); `probe-at 150 175`. Then remove the block and `probe-at 150 175`
     again.
  2. *Measure.* `home; z-tilt; mesh calibrate; mesh show`. Note the grid
     point with the highest value (H) and the lowest (L) and their values
     (bed X/Y = nozzle X/Y for this check).
  3. *Readout at Z1 (full compensation, fade-start 1).* `move X<H> Y<H>
     Z5`, then `move Z1`, then `position`. Same for L.
  4. *Gap at Z1.* At H and at L (still at Z1) slide the 1 mm feeler blade
     under the nozzle.
  5. Only after 1 to 4 pass: `move Z0.2` at H, at L and at the centre,
     paper test at each (raise to Z1 between points).
  6. `mesh calibrate` again; a single-layer 0.2 mm square of 250 x 250 mm.
- **Expected:**
  1. With the block the height is the block's thickness (+-0.05 mm) above
     the bare-bed one. Near 0 with the block means the probe was not over
     the mark: the offset's sign or axis is wrong (fix `probe-offset`,
     re-run before anything else).
  2. 25 points, serpentine; range below `max-range 1` (a bed with more is
     refused and says so); the mesh is 0 at X150 Y150.
  3. `position` prints `logical Z1.0000` and a `motor - logical` equal to
     the mesh value printed by `mesh show` for that point, same sign (+
     at H: the motors raise the nozzle over the high spot; - at L), fade
     1.000.
  4. The 1 mm blade slides with the same light drag at H and at L. Tight
     at H (or loose at L) by about twice the mesh value means the sign is
     flipped: `mesh clear`, stop, report.
  5. Same paper drag at H, L and the centre.
  6. The two meshes agree point by point within twice `sample-tolerance`;
     the square's line width is uniform across the bed. VERIFY the region
     (`min 30 30`, `max 270 270`) keeps the probe on the bed and off the
     clips.
