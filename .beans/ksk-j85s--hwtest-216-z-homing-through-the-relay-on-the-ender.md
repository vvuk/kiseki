---
# ksk-j85s
title: "hwtest 216: Z homing through the relay on the Ender 3 (needs the user)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 216 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 216" or "#216" mean this bean).

Implementation: none named by a bean id (see "Closes" below)
Related beans named in the text: ksk-k3gr, ksk-5ocr, ksk-94fx, ksk-38qu

The probe approach since ksk-k3gr: one continuous triggered move while
the reading is far, stopped by the device at the range entry height
(about 4 mm), then checked steps of at most 1 mm (`docs/eddy-probe.md`
"The far move", "Approach bounds"); with Z unhomed the bound is the Z
travel plus 2 x retract (254 mm on the bench config, which sets no
`home-max-approach`), so homing works
from any height, and a probe that never triggers is not stopped by
distance before the bed (accepted trade-off). Every Z step in one
interactive `machine` session (the Z session rule of the eddy section).

- [ ] First at reduced Z run current (half the config's), then normal:
  after #214 and #215, `home z` at 5 mm/s, then at 3 mm/s, 10 times each;
  record the reported stop latency and overshoot (simulator: 4.2 ms;
  the entry stop's overshoot about speed x latency, 0.02 mm at 5 mm/s)
  and the repeatability of the homed Z (paper test or a dial gauge),
  starting from about 20 mm. The user watches with a hand on the power
  switch; a probe that never triggers is not stopped before the bed
  (the Z travel bound), so stop it by hand if the nozzle reaches about
  2 mm without stopping.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** with the stepped approach (before ksk-k3gr). 3 mm/s, 250 us clock limit: 7 of 9 homed, 2 FAULTED on the Eddy USB's clock model (348 and 289 us): ksk-94fx (limit 350 us per device, refusal instead of fault). After that: 15 homed, then 1 FAULTED `StopUnconfirmed([0])` (a trigger between the two disarms, reproduced on the simulator; ksk-94fx at-rest case, ksk-38qu). With that built in: 40 of 40 at 3 mm/s (2.6 to 2.9 s each) and 20 of 20 at 5 mm/s (2.1 to 2.3 s). No stop latency or overshoot figures: the daemon prints none. Not done: reduced run current, a dial gauge.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
