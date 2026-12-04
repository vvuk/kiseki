---
# ksk-g33p
title: 'hwtest 257: Pressure advance changed mid-run: no visible stop or blob (ksk-9ubx)'
status: todo
type: task
created_at: 2026-12-04T05:34:56Z
updated_at: 2026-12-04T05:34:56Z
parent: ksk-0juz
blocked_by:
    - ksk-c3ih
---

Implementation: ksk-9ubx

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`.

Nothing of ksk-9ubx has run on hardware. Needs hwtest 176 passed (shaping and advance print on the printer).

**Equipment:** the Ender 3, filament, calipers, eyes (or a camera) on the nozzle.

**Setup:** `pressure-advance 0.03` in `extruder` (default smooth time 0.04 s); no shaper needed. Hot end at print temperature.

**Do:** print a single-wall square tower (40 mm sides, 0.2 mm layers, 60 mm/s) whose G-code sets `SET_PRESSURE_ADVANCE ADVANCE=<K>` at the start of every layer, K rising from 0.01 to 0.08 in steps of 0.005; then a second tower where `M900 K<value>` alternates between 0.02 and 0.06 in the middle of a straight wall on every layer. Run through the daemon (`kiseki-cli batch <file> --stats`).

**Expected:**

- [ ] The toolhead does not stop at any change (no pause at the change points; the end-of-run report shows no more stops than the same file without the changes; job time within 1 %).
- [ ] No blob or gap at the change points on the walls (inspect, photograph).
- [ ] The corners change with K as the tower rises (the tuning works).
- [ ] M114 at the end equals the last G-code position; no fault; least queued motion at or above 100 ms on every device.
- [ ] `SET_PRESSURE_ADVANCE SMOOTH_TIME=0.06` (longer than the run started with) stops once: it waits for queued motion, as documented.
