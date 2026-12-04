---
# ksk-byr5
title: 'hwtest 199: Unplug and replug USB under the daemon (ksk-dbvq) (needs the user)'
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T00:14:42Z
parent: ksk-esyi
---

Hardware test 199 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 199" or "#199" mean this bean).

Implementation: ksk-dbvq

- **Energised:** X and Y drivers enabled; X and Y home and move, and a
  move is cut by pulling the cable. No heater, no Z, no E.

- [ ] **Closes:** a lost link while idle and mid-move: the machine faults
  with the device's link failed, nothing reconnects by itself,
  `reconnect` brings the board back; the device side stops on its own.
- **Equipment:** as #197, heaters off (no heater is switched in this
  test).
- **Do:**

  ```sh
  $C enable; $C home x y
  # (a) idle: pull the USB cable
  $C status          # faulted (link lost); device main: link lost
  # wait 10 s: status still faulted; motors released by the board's
  # host-loss timeout (5 s): shafts turn by hand
  # (b) plug the cable back in:
  $C status          # still faulted (no automatic reconnect)
  $C recover         # refused: link lost
  $C reconnect       # bring-up: machine configured (motors released)
  # (c) mid-move: $C gcode G1 X200 Y200 F1200 &  then pull the cable
  ```

- **Pass:** (a) `faulted` within 1 s of the pull, the reason names the
  link; drivers released by the board within about 5 s (host-loss
  timeout); (b) no bring-up until `reconnect`; `reconnect` answers within
  a few seconds and `status` is `idle` with the device connected;
  (c) motion stops at the pull or once the segments already queued on
  the board have run (record which and how far it went past the pull),
  then the same as (a) follows.
- **Output to keep:** daemon stderr, `status` at each step.


**Result 2026-12-03.** Session 2026-12-03 (bench agent; main ff17e3ec; config configs/printers/ender3-eddy-usb-hwtest.kdl, both devices; images from main flashed today by cargo build-fw --flash: main build hash 0x28833682797d6127 (Katapult USB), eddy 0x4a7fb55de4809938 (RP2040 ROM); daemon kiseki-printer release build with --no-listen --data in a scratch dir; raw logs kept in the session's scratch results directory) The pull was a SOFTWARE USB UNBIND: `echo 7-1.4.1 | sudo tee /sys/bus/usb/drivers/usb/unbind` (and bind to replug); the board stays powered. Accepted as the test by the user (via the coordinator, 2026-12-03).
- (a) idle, X/Y enabled and homed: faulted seen 0.27 s after the unbind (status polled every 20 ms); reason "device `main` link lost: Io(BrokenPipe)"; device main 'link lost; reconnect once it is back'; still faulted 10 s later. Board released by itself: the next bring-up reported 'held fault HostLost (System, Shutdown, detail 5000)'.
- (b) after rebind: still faulted, no bring-up; recover refused ('link lost ... restart the machine'); reconnect answered in 0.39 s: idle, configured, both devices connected, HostLost cleared as a warning.
- (c) mid-move (G1 X200 Y200 F1200 from X20 Y20, unbind 2.01 s after sending): faulted after 0.033 s, move failed with the link reason; board afterwards: X = Y = 46.83 mm, stream_ticks 19170 (1.917 s of motion), every motor enabled:false read before any new session opened the port; held fault 'HostLost (System, StopMotion, detail 0)'. So motion stopped at about the unbind (no more than the ~0.1 s of queued segments; the send-to-start latency is not separately known).
- Not observed by hand: shafts turning (judged from the board's enabled:false and the HostLost fault).

## Summary of Changes
199 passed on 2026-12-03 with a software USB unbind standing in for the cable pull: fault 0.27 s (idle) / 0.03 s (mid-move), no automatic reconnect, recover refused, reconnect 0.39 s, the board stopped and released by its host-loss timeout.
