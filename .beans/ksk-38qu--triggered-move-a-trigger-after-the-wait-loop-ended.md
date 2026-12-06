---
# ksk-38qu
title: 'Triggered move: a trigger after the wait loop ended reaches a motor device already disarmed (StopUnconfirmed)'
status: todo
type: bug
priority: normal
created_at: 2026-12-03T04:33:16Z
updated_at: 2026-12-06T19:04:27Z
---

From the ksk-94fx review (2026-12-02, point 5), by code reading only; seen once in 16 probe homings on hardware (Ender 3, SKR + Eddy USB) as 'StopUnconfirmed([0])'.

kiseki-host trigger.rs: the wait loop ends at planned end + settle once no member moves; the disarm then goes to the motor devices first and the sensor device last. A sensor that crosses its threshold in that gap (an eddy probe resting at the trigger height, by noise) fires, the relay's stop reaches a motor device with no arming left, and the report says the trigger fired with no real stop recorded. ksk-94fx made the probe approach accept this when every member had finished its step; the race itself is still there for every caller (switch endstop, z-tilt, mesh probing).

- [ ] Confirm on hardware: the stop-path detail logged when the at-rest branch is taken (trigger instant against the motion end and the motor device's disarm reply; whether the Triggered event arrived during the wait)
- [x] Fix direction: disarm the sensor device first (then no trigger can fire after the motor devices are disarmed), or decide the outcome from the disarm acks in that order
- [x] Simulator test that places a trigger in the gap

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 216 (ksk-j85s, completed)

## Fix (simulator, 2026-12-06)

The sensor device is now disarmed first (`kiseki-host` `trigger.rs`:
`involved` starts with the sensor; `Guard::disarm` documents why). After
its ack no trigger can fire, and a trigger that fired before it precedes
the ack on the sensor's link, so the hub reader has already queued the
relayed stop on each motor link, and the client's next send there (the
motor device's disarm) writes it first. The motor device records
`StopMessage` (also at rest) instead of meeting the stop disarmed.

- Test `kiseki-host` `triggered.rs`
  `trigger_between_the_wait_and_the_disarm_is_a_confirmed_stop`: the
  sensor input closes when the host sends the first `group/disarm` (motors
  at rest, travel done), three link-delay pairs. Before the fix
  `StopUnconfirmed([0])`, now `Triggered` with a `StopMessage` stop.
- `kiseki-machine` `eddy_probe.rs`
  `eddy_probe_trigger_after_the_step_with_the_motors_at_rest_homes`
  reproduced the old race on purpose; it now sweeps 40-60 ms and asserts
  no `StopUnconfirmed` note and the right Z. The at-rest branch
  (ksk-94fx) stays as the fallback for a stop lost on the way, unit-tested
  in `at_rest_tests`.
- Docs: `docs/triggered-stops.md` (step 7), `docs/eddy-probe.md`,
  `docs/dev/08-triggered-stops.md`, `docs/dev/12-status.md`.

Stays open for the hardware-confirmation item (not run): on the Ender 3 the at-rest note should no longer appear over many probe homings.



Review 2026-12-06, finding 6 (fixed in the fix round): at the hard deadline with members still moving (`timed_out`), the stop to the motor devices is now queued before the disarms, as on the error path; with the sensor disarmed first their stop otherwise waited behind the sensor's disarm (a full request timeout if the sensor had gone silent). Test: `kiseki-host` `members_still_moving_at_the_hard_deadline_are_reported` now asserts a `StopMessage` stop, not the disarm.
