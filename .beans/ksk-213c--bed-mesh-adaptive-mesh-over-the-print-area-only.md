---
# ksk-213c
title: 'Bed mesh: adaptive mesh over the print area only'
status: completed
type: feature
priority: normal
created_at: 2026-11-28T18:23:43Z
updated_at: 2026-12-06T19:56:38Z
---

Follow-up of ksk-lddy. Measure only the region the print uses (from the G-code's extents or slicer object labels), with the grid density of the config, to save probing time. Needs: the print extents before the start G-code, a mesh region per run (today bed-mesh min/max are fixed in the config).


## Hardware tests

- hwtest 278 (ksk-5z4r, todo): adaptive mesh in a print job on the Ender 3 (blocked by 146, 147)
- hwtest 279 (ksk-3mkr, todo): the switch probe's direct zero reading at the homing point, adaptive run on the Trident (blocked by 145 and 278)

## Summary of Changes

- `kiseki-machine` (`mesh.rs`): `MeshArea`, `MeshRegion`, `mesh_region(cfg, area)`:
  the area is clamped to the configured region; per axis `ceil(width / h)`
  cells of the configured spacing (1..configured), centred and shifted inside.
  `Machine::bed_mesh_calibrate_area(area, progress)`
  (`bed_mesh_calibrate` = whole region). The stored mesh covers only that
  grid; outside it the clamped edge values apply (curvature bound, `max-range`
  and `below-min` hold whatever the region; argument in the module docs and
  host-architecture.md "Region of a run"). Switch probe: a homing point
  outside the measured grid is probed directly after the grid
  (`MeshEvent::Reference`), as the eddy probe always does; if the probe cannot
  reach it, the grid grows toward it (then the zero is clamped, as for the
  whole region). This also applies to a configured region that does not
  contain the homing point.
- `kiseki-gcode`: `extents.rs`, the pre-scan: the bounding box of extruding
  moves (G0/G1 with X/Y and net-positive E; G2/G3 by their chords),
  following G90/G91, M82/M83, G92, G28. `Job::open` (in the line-counting
  pass) and `Job::from_text` scan; streams and macro jobs are not scanned.
  The interpreter's `print_area` carries it. `BED_MESH_CALIBRATE
  MESH_MIN=x,y MESH_MAX=x,y` and `ADAPTIVE=1 [ADAPTIVE_MARGIN=mm]`
  (`MeshRequest`); notes on the area, the grid and clipping; with no print area
  it falls back to the whole region with a note. `G29` stays without
  parameters. Macros pass the parameters through (tested).
- No change to the wire, the evaluator, the firmware, `kiseki-api`, the CLI or
  the web: `mesh.get`, `mesh show` and the status report already carry the
  mesh's own corners and counts.
- Docs: host-architecture.md "Region of a run" and "Print extents", config.md,
  user guide 06/07/09/11, dev 12-status.
- Tests: unit tests (region derivation sweep, extents scan: absolute/relative,
  G92, arcs, retract/travel, nothing extruded, 500k lines); simulator tests in
  virtual time (machine: sub-region on switch and eddy, values matching the
  whole mesh, physical zero, clamping outside, grid growth, bad area; G-code:
  adaptive job counts and places the points and reproduces the bed, the
  fallbacks, the explicit region from the console and partly outside, a start
  macro, parsing).
- Fix round (review): the scan resets every G92 offset on any G28 and drops
  leading `(...)` comments like the interpreter; a G92 X/Y on a position the
  scan does not know gives `PrintArea::Incomplete` (whole region, true note);
  the "measuring" note takes its grid from `Machine::bed_mesh_region`, the
  same function the run uses (growth toward the homing point included);
  `ADAPTIVE` stays literal `0`/`1`, as `SET_GCODE_OFFSET MOVE`.
- Follow-ups: ksk-wkve (area from slicer object labels); ksk-bsld (scan cost
  on the daemon's core thread).
