---
# ksk-x37f
title: "hwtest 198: Emergency stop latency on real USB (ksk-dbvq) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 198 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 198" or "#198" mean this bean).

Implementation: ksk-dbvq

- **Energised:** X and Y drivers enabled; X and Y home and move (a long
  move is stopped). No heater, no Z, no E.

- [ ] **Closes:** the PROPOSED 100 ms target of the daemon's `estop`
  (frame to every device's halt acknowledged) on the SKR over USB, and
  the longest machine-lock hold seen in a session (the OPEN worst case).
- **Equipment:** as #197; optional: the logic analyser on a STEP pin
  (EXP1 header not needed; the X STEP test point) for the wire-to-stop
  time.
- **Do:**

  ```sh
  $C gcode G1 X20 Y20 F6000
  $C gcode G1 X200 Y200 F1200 &      # a long slow move, not waited for
  sleep 2; time $C estop              # wall time of the whole client call
  $C status                           # faulted: emergency stop (api); motors released in ...
  $C recover; $C home x y
  # Repeat three times, then once with SIGUSR1 instead of the CLI:
  kill -USR1 $(pidof kiseki-printer)
  # State document: the session's longest machine-lock hold
  echo '{"id":1,"method":"state.get"}' | nc -U $XDG_RUNTIME_DIR/kiseki.sock | grep -o '"lock_hold_max_s":[0-9.e-]*'
  ```

- **Pass:** each `estop` answered `halted: true` within 100 ms of `time`'s
  real (the client's connect and hello included; record each value); the
  toolhead stops at once and stays; motors stay energised until the
  release timeout; `lock_hold_max_s` recorded (a homing holds the lock for
  its approach: up to the homing time; the stop does not wait for it, the
  abort flag ends it). With the analyser: last STEP edge within one motion
  tick of the halt frame on USB (record).
- **Output to keep:** the `time` values, `status` after each stop, the
  `lock_hold_max_s` value.
