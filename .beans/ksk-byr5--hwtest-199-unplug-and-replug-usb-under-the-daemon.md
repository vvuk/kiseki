---
# ksk-byr5
title: "hwtest 199: Unplug and replug USB under the daemon (ksk-dbvq) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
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
