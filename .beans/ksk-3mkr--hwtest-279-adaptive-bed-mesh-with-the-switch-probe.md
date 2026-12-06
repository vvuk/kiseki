---
# ksk-3mkr
title: 'hwtest 279: Adaptive bed mesh with the switch probe: the direct zero reading at the homing point (Trident)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T20:13:14Z
updated_at: 2026-12-06T20:13:14Z
parent: ksk-jnvq
blocked_by:
    - ksk-dbrm
    - ksk-5z4r
---

Implementation: ksk-213c

- [ ] **Closes:** the switch probe's zero read directly at the homing point when the adaptive grid does not contain it (`MeshEvent::Reference` with a switch probe; ksk-213c): the grid, the zero and the compensation at the homing point and the grid's corners on the real bed. On the Trident (homing point X150 Y100, with the probe at the nozzle or its offset) almost every adaptive run takes this path; hwtest 278 (Ender, eddy probe) never does.
- **Equipment:** the Trident with the Manta M8P and EBB36, Z homed on the toolhead probe and the whole-region mesh already passing (143 to 145); paper; the operator at the e-stop for every move below Z5.
- **Setup:** one daemon session on `configs/printers/trident-manta-ebb36.kdl`. A small sliced part (20 x 20 mm, two layers) placed off-centre, for example around X220 Y180, so its grid does not contain X150 Y100; start G-code: heat, `G28`, `Z_TILT_ADJUST`, `G28 Z`, `BED_MESH_CALIBRATE ADAPTIVE=1`, then the print.
- **Do:** 1. `mesh clear`; print the file (`kiseki-cli print FILE`); keep the console output. 2. `mesh show`. 3. After the print, with the mesh on, put a sheet of paper under the nozzle at the homing point X150 Y100 (`G1 X150 Y100`, Z at 0.2 mm) and at one grid corner; compare the drag. 4. `mesh calibrate` (the whole region) and compare the values at the points both grids share.
- **Expected:** 1. The console shows `bed-mesh: print area ...`, `bed-mesh: measuring ... n x m points` naming the grid probed (after any growth toward the homing point), exactly n x m point lines and one `zero reading at the homing point X150.0 Y100.0`. 2. The mesh covers only that grid and its zero is the reading. 3. The paper drag is the same at the homing point and at the corner (the compensation is zero at the homing point, the Z0 calibration spot). 4. Shared points agree within twice `sample-tolerance` plus the bed's drift between runs (record the worst).
