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

- [ ] **Closes:** the user's method (decision 2026-12-01): repeated
  guarded jogs of a typed distance inside a calibration session until
  the nozzle touches the bed (`docs/eddy-probe.md`, "User procedure").
- **Do:** one session (Z session rule): Start, carriage lifted by hand
  to 20 mm (ruler; never above 22), `enable`, `home x y`, `eddy-probe-calibrate start`,
  `zjog 1` (must go up), then `zjog -5` while the gap is clearly larger
  than 5 mm, smaller jogs below, `zjog -0.1` and `-0.02` with paper;
  `eddy-probe` at about 5 mm on the way. Then `eddy-probe-calibrate abort`, `zjog`
  is refused outside the session; End.
- **Expected:** the nozzle ends where intended without touching the bed
  harder than the paper; each jog moves exactly its distance; `eddy-probe`
  shows a frequency clearly above the free-air one (190) and no flag;
  the budget (`max-descent` 25) is never reached by a normal approach
  (20 mm lift); do not try to reach it here (test 95 exercises it with
  a small budget). Record how many jogs
  and how long it took.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** done by the user with `eddy jog` through the daemon: about 74 mm of descent (the carriage started much higher than 20 mm), three `reset-jog` budget resets, then paper. The 5 mm jog limit and the budget made this slow: ksk-nbu7 (user: rework).

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
