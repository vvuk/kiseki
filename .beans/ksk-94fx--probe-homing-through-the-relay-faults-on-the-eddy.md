---
# ksk-94fx
title: Probe homing through the relay faults on the Eddy USB's clock model (uncertainty above 250 us)
status: completed
type: bug
priority: high
created_at: 2026-12-03T04:10:57Z
updated_at: 2026-12-03T06:11:42Z
---

Hardware session 2026-12-02 (ksk-5ocr): Ender 3, SKR Mini E3 as main, BTT Eddy USB as eddy on its own USB cable, daemon without real-time priority (refused, OS(1)), Z homing by the probe at 3 mm/s. 2 of 8 'home z' ended with the machine FAULTED: 'homing z: triggered move failed: clock model of device 1 too poor: uncertainty 348.428us' and '... 289.151us'. The 6 others homed and repeated within 4 um.

Two separate things:

- [x] Fault instead of refusal. crates/kiseki-machine/src/eddy_probe.rs (the stepped approach, about line 1125): HostError::ClockQuality is retried 3 times, then falls into the generic TrigErr::Host arm, which faults the machine (every device halted, homing of X and Y lost). The switch-endstop path (homing.rs approach) and ztilt.rs return a refusal there ('try again'; nothing was armed or sent). The retry count also looks shared by all the 1 mm steps of one approach (check). The message names 'device 1' instead of the device name.
- [x] The Eddy USB's clock model is too close to the limit (limit 350 us per device; the cause is ksk-y5oo). ClockPolicy::max_uncertainty is 250 us (PROPOSED default, kiseki-host trigger.rs; MachineOptions too). Measured on this board earlier the same day (test 214): eddy 191 us after 30 s (387 us at first), main 75 us. Find out why the RP2040's clock exchange is that much worse than the G0's on the same hub (candidates, none checked: the reply waits behind an LDC1612 poll of 0.5 to 2.9 ms, test 213; the 250 samples/s stream shares the link; host threads without real-time priority) and either improve it or set the limit from what a relayed probe stop needs. For probe homing Z is set from a stationary reading afterwards, so the trigger tick's clock mapping does not set the accuracy (350 us at 3 mm/s is 1 um).
- [x] Hardware re-test: 20 homings without a clock fault (test 216): 75 homings on 2026-12-02 (15, then 40 at 3 mm/s, 20 at 5 mm/s), no clock fault or refusal.

## Fix round 2026-12-02 (session ksk-5ocr, branch eddy-usb-hw2)

- Refusal instead of fault: eddy_probe.rs returns a homing error for ClockQuality after the retries (nothing armed; X/Y stay homed), with the device name and the limit; each approach step has its own three retries. Simulator test eddy_probe_device_clock_too_poor_is_a_refusal_not_a_fault (jitter on the probe device's link).
- Limit 350 us by default and per device: device child max-clock-uncertainty-us (50 to 5000) in kiseki-config; kiseki-host Device::max_uncertainty; the machine's move check uses the same per-device value (user decision 2026-12-02; docs/decisions.md, config.md, triggered-stops.md).
- Investigation of the Eddy USB's clock quality split into ksk-y5oo.
- Also: the kiseki-fwbuild tests that walk configs/printers no longer trip over a generated calibration file.
- NOT yet: independent review; the hardware re-test (20 homings).

## Review fix round 2026-12-02 (bookmark ksk-94fx-fix)

- Sensorless (stall) homing now refuses on a clock model above the device's limit after the retries, like every other homing path (was a machine fault). Test sensorless `a_poor_clock_on_the_stall_device_is_a_refusal_not_a_fault` (fails on the old code with `Faulted`).
- At-rest `StopUnconfirmed` in the eddy approach: predicate `every_motor_finished_before_the_trigger` with unit tests (mid-step trigger with the motor run to its end, stopped short, several Z motors: all still fault); the event and `stop_path_detail` go into the new `HomingReport::notes`, returned by `G28` as its reply and printed by `kiseki-cli machine home`. Reproduced on the simulator: the trigger after the step's wait has ended, between the mainboard's disarm and the eddy device's (mainboard replies slowed to 10 ms): `StopUnconfirmed([0])` with every motor at its planned end, the signature of the hardware event; test `eddy_probe_trigger_after_the_step_with_the_motors_at_rest_homes` (fails with the branch removed). PROPOSED row in docs/decisions.md; docs/eddy-probe.md "Approach bounds", docs/host-architecture.md.
- Later-step clock refusal: `eddy_probe_clock_refused_on_a_later_step_leaves_nothing_armed` (Z moved down 4 mm, then refused; nothing armed, no route, X move lands). New test hooks: `Machine::leftover_stop_state` (group/list per device, hub route count), `Hub::route_count`, `SimPrinter::jitter`.
- Message wording "Z moved down N mm"; `ClockPolicy::max_uncertainty` documented as replaced by a device's own limit.
- NOT yet: the hardware re-test (20 homings).

## Summary of Changes

Landed on main 2026-12-02 with ksk-k3gr (gate passed on the rebased result; the EBB36 eddy image's known 64-byte overflow, ksk-k1u0, excepted).

- Probe Z homing, sensorless homing: a clock model that stays above its limit is a refusal ('try again'), not a machine fault; nothing is armed or sent; each approach step has its own three retries.
- Clock uncertainty limit 350 us by default (was 250) and per device: max-clock-uncertainty-us in the device node (user decisions 2026-12-02).
- A trigger that arrives after every motor finished its step (the gap between the two disarms, reproduced on the simulator) is a normal end of step, with a homing note; other stop-path failures fault with positions, stop causes and relay timestamps in the message. The race itself: ksk-38qu.
- Two reviews and a fix round; tests for the refusal on the first and on a later step, the at-rest case, leftover armings and relay routes.
- On hardware: no clock fault in 75 homings after the change; the refusal path and the at-rest branch were not seen to run there (the session's daemon predates the fix round). Why the Eddy USB's clock model is poorer than the SKR's: ksk-y5oo.
