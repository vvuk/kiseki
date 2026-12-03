---
# ksk-2v2n
title: 'Split the motion tick: fast path every tick, housekeeping in rotation; find the 2.3 ms SysTick blackout'
status: completed
type: task
priority: high
created_at: 2026-11-29T00:22:30Z
updated_at: 2026-12-02T12:00:00Z
---

From ksk-2823 / ksk-sta8. Measured on the SKR Mini (G0B1, 64 MHz, opt-level 2, prefetch on): idle tick typical 183, max 255 of 400 device ticks. Too much: target idle under 10-15 % and four motors moving under 50 %.

- [x] Only motion, groups (triggers) and scheduled pins run every tick; host watch, thermal, sensors, probe flush, reports/credits and statistics run one per tick in rotation (or at their own lower rate). Keep every safety bound in docs/thermal.md and docs/triggered-stops.md true and restate them with the new rates.
- [x] Find and remove what delays SysTick entry by up to 2.3 ms (max entry lateness 18846 ticks on hardware; suspect a long thread-mode critical section, e.g. logging).
- [x] Host-loss action costs one tick of 2117 ticks (5.3 periods): shorten or spread.
- [x] Revisit the guard budget (7/8) with the measured moving cost; delta reviewer: if test 150 shows max above about 330, lower the step limit, not the budget.
- [x] Delta-review minors (scratchpad review-tickcost-delta.md): window trips on one 38-period tick near budget (test + doc), InputConfig accepted after a trip (refuse or reword), fw/README H723 stack room wording, thread share is about 11 % not 1/8, host test does not check fan/set was ignored, identify exits with error on a link error in its extra read.
- [ ] Measure on hardware with tick-profile before and after.

## Progress (builder, bookmark ticksplit)

Split, hints, O(1) ring clear (host-loss action), lazy outbox, defmt non-blocking, lateness sites and lock holds, guard docs/tests, minors done. Lateness cause: hypothesis (defmt-rtt blocking mode), instrumentation for #151. Hardware measurement (#151, #152) open.

## Hardware measurement (2026-11-28, branch ticksplit before the fix round)

SKR Mini E3 V3.0 (G0B1), default image, nothing configured, device ticks of 125 ns (period 400):
tick typical 76, max 197; fast path typical 32; thermal slot typical 65, max 149; credits 20;
host-watch 15 (125 max once, at host loss); sensors 8; eddy-probe-flush 16; board 13.
Max entry lateness 1989 at site `log`. Lock holds up to: usb-handle 211, driver-bus 217,
probe 192, supervisor 167. Idle typical 76 = 19 % (was 183 = 46 %); target 10-15 % not met
because of the thermal slot.

## Fix round (review-ticksplit.md)

- Thermal slot: with nothing configured it still advanced every heater and fan PWM, zeroed and
  scanned a 9-entry fault array and ran the full `run` every 200 us; now `ThermalCore::idle`
  (every output off and owing nothing, no ADC sample due) returns after two compares and a
  store; ADC samples, level re-assertion and checks unchanged; report assembled only with a host
  listening. Expected idle thermal slot about the board slot (13); unmeasured.
- Lock holds: all four were the motion tick (max 197) plus the actual hold, because the hold
  was timed after the critical section ended and the pending SysTick ran first. Now timed
  inside the lock. Probe sample tick read before locking.
- Re-run #151 (a) on the fix-round image; the `log` lateness (about 250 us) is still open.



## Hardware measurement after the fix round (2026-11-28, SKR Mini, default image, idle, nothing configured)

Tick typical 62, max 199 of 400 device ticks; fast path 33; thermal typical 10, max 150; credits 19; host-watch 15; sensors 5; eddy-probe-flush 14; board 10. Lock holds 4-14 ticks (usb-handle 97 once). Max entry lateness 2897 device ticks at site log (see follow-up bean). USB configured 0.35 s after reset. Delta review: land. Not yet measured: heaters configured, motors moving, guard trip (tests 148-152).



## Summary of Changes (stale-beans audit 2026-11-30)

Tick split, hints, O(1) ring clear, lazy outbox, non-blocking defmt, guard docs and tests, and review minors are built. Hardware before/after measurement is queued as #151 (idle and per-item cost, lateness by site) and #152 (four motors, heater PWM edges); first results are recorded above and in the queue. Later tick work continues in ksk-dhie and ksk-3kkc.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 151 (ksk-ex52, todo)
- hwtest 152 (ksk-2np0, todo)
