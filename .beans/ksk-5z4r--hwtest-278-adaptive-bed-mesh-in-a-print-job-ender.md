---
# ksk-5z4r
title: 'hwtest 278: Adaptive bed mesh in a print job (Ender 3, eddy)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T19:51:37Z
updated_at: 2026-12-06T19:56:39Z
parent: ksk-jnvq
blocked_by:
    - ksk-0ctp
    - ksk-xrjb
---

Implementation: ksk-213c

- [ ] **Closes:** the adaptive mesh on hardware: a print job whose start
  G-code has `BED_MESH_CALIBRATE ADAPTIVE=1` probes only the grid around
  its print area, the zero stays at the homing point, and the first layer
  over that area is as good as with the whole mesh (ksk-213c).
- **Equipment:** the Ender 3 with the Eddy USB, calibrated, as in 146 and
  147 (which must have passed: the whole-region mesh and a full print with
  it); paper; the operator at the e-stop for every move below Z5.
- **Setup:** one daemon session (`kiseki-printer --config
  configs/printers/ender3-skr-mini-eddy.kdl`, then `kiseki-cli`). A small
  sliced part (a 20 x 20 mm square, two layers) placed off-centre, for
  example around X60 Y160, with the slicer's purge line at the bed's
  front edge removed or noted; its start G-code: heat, `G28`,
  `BED_MESH_CALIBRATE ADAPTIVE=1`, then the print.
- **Do:** 1. `mesh clear` if a mesh is held. Print the file
  (`kiseki-cli print FILE`); keep the console output. 2. `mesh show`.
  3. After the print, `G28`, `mesh calibrate` (the whole region) and
  `mesh show`; compare the values at the points both grids share or, if
  none coincide, the whole mesh interpolated at the adaptive grid's
  points. 4. Repeat 1 with the purge line left in: the print area line
  must then reach the purge line.
- **Expected:** 1. Before probing the console shows `bed-mesh: print area
  X.. Y..` matching the part's footprint (plus any skirt, brim or purge)
  and `bed-mesh: measuring X.. Y.., n x m points` with the configured
  spacing (2 x 2 or 3 x 3 for this part on the 5 x 5 Ender grid), then
  exactly n x m `bed-mesh: point` lines and one `zero reading at the
  homing point`. The first layer looks the same as in 147 (even squish
  across the part). 2. The mesh shown covers only that grid. 3. Shared
  points agree within twice `sample-tolerance` plus the bed's drift
  between runs (record the worst). 4. The area and grid grow to include
  the purge line.
