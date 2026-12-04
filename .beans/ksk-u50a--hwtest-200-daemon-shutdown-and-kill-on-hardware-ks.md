---
# ksk-u50a
title: 'hwtest 200: Daemon shutdown and kill on hardware (ksk-dbvq) (needs the user)'
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T00:23:46Z
parent: ksk-esyi
---

Hardware test 200 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 200" or "#200" mean this bean).

Implementation: ksk-dbvq

- **Energised:** X and Y drivers enabled and homed; the hotend heater to
  50 °C only in the optional heater part, once #45 (IWDG) has passed.
  No Z, no E.

- [ ] **Closes:** SIGTERM leaves heaters off and drivers released; a
  SIGKILL is covered by the device (host-loss timeout).
- **Equipment:** as #197; for the heater part a hotend target of 50 °C
  only once #45 (IWDG) has passed, otherwise without a heater.
- **Do:**

  ```sh
  $C enable; $C home x y
  kill -TERM $(pidof kiseki-printer)     # (a) idle
  # restart the daemon, enable and home again, then:
  kill -KILL $(pidof kiseki-printer)     # (b)
  # restart, then (c): $C estop; kill -TERM ...; restart again
  ```

- **Pass:** (a) the daemon exits within 2 s, drivers released at once
  (shafts turn), the socket file is gone; (b) drivers released by the
  board within about 5 s of the kill (host-loss timeout), board LED as for
  a lost host; a new `kiseki-printer` comes up `idle` with the
  `HostLost` fault reported and cleared as a warning in its event log;
  (c) after the estop the restarted daemon comes up `faulted` (emergency
  stop latched before the daemon restarted), refuses `enable` and is
  `idle` only after `recover`.
- **Output to keep:** daemon stderr of both runs, the restart's events.


**Result 2026-12-03.** Session 2026-12-03 (bench agent; main ff17e3ec; config configs/printers/ender3-eddy-usb-hwtest.kdl, both devices; images from main flashed today by cargo build-fw --flash: main build hash 0x28833682797d6127 (Katapult USB), eddy 0x4a7fb55de4809938 (RP2040 ROM); daemon kiseki-printer release build with --no-listen --data in a scratch dir; raw logs kept in the session's scratch results directory)
- (a) SIGTERM idle (enabled, homed at X5 Y5): exit 0.10 s, socket gone; board read afterwards: every motor enabled:false, thermal configured 0.
- (b) SIGKILL after enable/home/move to X20 Y20: X motor read every 0.3 s: enabled:true up to 4.80 s, enabled:false at 5.10 s after the kill. Socket file left (expected after SIGKILL); the new daemon replaced it and came up idle with 'device `main` held fault HostLost (System, Shutdown, detail 5000) from a previous session; cleared' as a warning.
- (c) estop then SIGTERM (exit 0.18 s, socket gone, motors enabled:false): restarted daemon came up faulted 'emergency stop (api) (latched before the daemon restarted)', enable refused, recover -> idle (configured).
- Heater part NOT RUN: ender3-eddy-usb-hwtest.kdl configures no heater, and no other config was allowed for this session.
- Remaining for the user: shafts turn by hand after (a)/(b), the board LED as for a lost host in (b), and the optional heater part (needs a config with a hotend heater on this pair of images).


## Summary of Changes

Accepted as passed by the user on 2026-12-03 on the results of the 2026-12-03 session above: SIGTERM, SIGKILL with the board's host-loss release after about 5 s, and the latched estop across a restart observed on hardware, driver state read from the board. Not done: turning the shafts by hand, the board LED after SIGKILL, and the optional heater part (the session's config has no heater); the user accepted the test without them.
