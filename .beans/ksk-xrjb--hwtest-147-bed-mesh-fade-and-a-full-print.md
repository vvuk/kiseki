---
# ksk-xrjb
title: "hwtest 147: Bed mesh: fade and a full print"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 147 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 147" or "#147" mean this bean).

Implementation: ksk-lddy

- [ ] **Closes:** the fade and the compensation's effect on print quality
  and timing (ksk-lddy).
- **Requires:** 145 (Trident) or 146 (Ender 3) passed on that printer,
  steps 1 to 5.
- **Equipment:** that printer, a 20 mm calibration cube.
- **Do:** start G-code `G28` (Trident: `Z_TILT_ADJUST`), `G29`; print the
  cube in a corner of the mesh; watch Z during the first 10 mm.
- **Expected:** the Z motors move under the first layers and stop
  following the bed by Z10 (fade-end); no "below the guarantee" warning
  in the summary; the cube's bottom layers have even squish; top surfaces
  are flat (no mesh imprint above the fade).
