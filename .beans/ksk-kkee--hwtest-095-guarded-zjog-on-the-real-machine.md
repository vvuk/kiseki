---
# ksk-kkee
title: "hwtest 095: Guarded zjog on the real machine"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 95 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 95" or "#95" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the manual jog bounds (`zjog`, fix round budget; 5 mm
  per jog since 2026-12-01).
- **Do:** **a copy of the first-run config with `calibrate { max-descent
  8 }`** (the budget is exercised with this small value so the nozzle is
  never commanded blind below a safe height; never exhaust the first-run
  25 on the real bed). One session (Z session rule, but the carriage
  lifted to **15 mm above the bed, measured with a ruler**). The lowest
  height this test commands is 15 + 1 - 8 = **8 mm above the bed**; check
  the ruler before the first downward jog. `home x y; eddy-probe-calibrate
  start`, then:
  1. `zjog 1` (must go up: 16 mm);
  2. `zjog -5.5` (refused: over 5 mm per jog);
  3. `zjog -5` (moves exactly 5: 11 mm), `zjog -2.5` (8.5 mm; down 7.5
     of 8);
  4. `zjog -1` (refused: 8.5 > the budget of 8, nothing moves), `zjog
     -0.5` (accepted: 8 mm above the bed, down 8 of 8), `zjog -0.1`
     (refused);
  5. `eddy-probe-calibrate abort`, `eddy-probe-calibrate start`, `zjog -0.1`
     (refused: the budget survives the abort);
  6. `zjog 5` three times (13, 18, 23 mm: up 16 = 2 x 8, net up 8), then
     `zjog 0.5` (refused: net up and total up bounds);
  7. `eddy-probe-calibrate reset-jog` (prints the warning; the nozzle is 23 mm
     up and visibly clear), `eddy-probe-calibrate abort`, `zjog -0.1`
     (refused: no session).
- **Expected:** each refusal says why and moves nothing; every accepted
  step moves Z by exactly the asked amount (feeler / ruler); the nozzle
  is never below 8 mm above the bed.
- **Also (top of the axis):** with Z homed before `start`, an up jog past
  the axis top is refused. With Z unhomed the top is unknown: starting
  near the top (say 240 of 250 mm) the net-up allowance (8 mm here, 25
  in the first-run config) can reach it and the carriage stalls against
  the top (not the bed); do this part from mid-travel only and check the
  refusal at the net-up bound.
