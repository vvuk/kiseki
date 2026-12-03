---
# ksk-cwj1
title: "hwtest 193: Getting an unhomed Z to the bed (needs the user)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 193 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 193" or "#193" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the user's method (decision 2026-12-02, ksk-nbu7, which
  replaced the guarded jogs of 2026-12-01): `force-move z=...` of any
  distance until the nozzle touches the bed (`docs/eddy-probe.md`, "User
  procedure").
- **Do:** one session (Z session rule): carriage lifted by hand to 20 mm
  (ruler), `enable`, `home x y`, `eddy-probe-calibrate start`,
  `force-move z=-15` (one move), then smaller (`z=-2`, `z=-0.5`,
  `z=-0.1`, `z=-0.05`) until the nozzle just touches; `eddy-probe` at
  about 5 mm on the way. Then `eddy-probe-calibrate abort`; End. Also
  once from much higher (the carriage at about 80 mm): `force-move
  z=-70` in one move, then as above.
- **Expected:** the nozzle ends where intended without pressing into the
  bed; each move goes exactly its distance; `eddy-probe` shows a
  frequency clearly above the free-air one (190) and no flag. Record
  how many moves and how long it took (the first run with jogs took
  fourteen jogs and three budget resets for about 74 mm).

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** done by the user with `eddy jog` through the daemon: about 74 mm of descent (the carriage started much higher than 20 mm), three `reset-jog` budget resets, then paper. The 5 mm jog limit and the budget made this slow: ksk-nbu7 (user: rework).

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
