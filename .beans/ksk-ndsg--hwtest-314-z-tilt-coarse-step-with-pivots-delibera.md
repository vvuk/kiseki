---
# ksk-ndsg
title: 'hwtest 314: Z tilt coarse step with pivots deliberately swapped on the Trident: the prediction check undoes the step (ksk-kejx)'
status: todo
type: task
priority: normal
created_at: 2026-12-07T22:47:34Z
updated_at: 2026-12-08T00:21:37Z
parent: ksk-jnvq
blocked_by:
    - ksk-er81
---

Hardware test 314 (docs/ztilt-coarse-level-proposal.md section 11, test 2).

Implementation: ksk-kejx

- [ ] **Closes:** the prediction check of a coarse step on real hardware: pivots deliberately mis-declared, the first coarse step caught and undone exactly, Z still homed.
- **Equipment:** the Trident as in hwtest 313 (passed first), a scratch copy of `configs/printers/trident-manta-ebb36.kdl` with the X/Y of `z-front-left` and `z-front-right` swapped.
- **Setup:** motors released; turn the FRONT-LEFT screw by hand so the bed there stands about 2.4 mm higher than level (the plane then needs about +2.4 at `z-front-left`; a left/right component, which swapped front pivots get wrong). `G28` with the real config, `PROBE_AT` at the three points: record the heights. Then the daemon on the scratch copy.
- **Do:** `M17`, `G28`, `Z_TILT_ADJUST`; then, still on the scratch copy, `PROBE_AT` at the three points.
- **Expected:** one `coarse step 1` line, then `coarse step 1 check: ... FAILED` and the error "coarse step 1: at the probe point ... the bed moved by ... where the declared pivots predict ... the pivots are probably mis-declared ... every correction of this run was undone (...), Z stays homed". The three heights after match those before within 0.02 mm (the undo restored the start: whole microsteps back). The nozzle never touches the bed during the step and its undo (both parked over the pivots' centre at 5 mm).
