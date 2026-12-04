---
# ksk-x37f
title: 'hwtest 198: Emergency stop latency on real USB (ksk-dbvq) (needs the user)'
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T00:14:42Z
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


**Result 2026-12-03.** Session 2026-12-03 (bench agent; main ff17e3ec; config configs/printers/ender3-eddy-usb-hwtest.kdl, both devices; images from main flashed today by cargo build-fw --flash: main build hash 0x28833682797d6127 (Katapult USB), eddy 0x4a7fb55de4809938 (RP2040 ROM); daemon kiseki-printer release build with --no-listen --data in a scratch dir; raw logs kept in the session's scratch results directory) No logic analyser.
- Estop at standstill first (after G1 X20 Y20): faulted 'emergency stop (api)', enable refused while latched, recover -> idle.
- Three long moves (G1 X200 Y200 F1200 from X20 Y20, estop 2 s in) by kiseki-cli estop: client wall time (date before/after the whole call, connect and hello included) 10.53, 10.40, 10.46 ms; each answered 'halted: heaters off, every device halted, motors kept enabled'. Event log: request -> 'machine faulted' 3 ms each.
- SIGUSR1: 30.6 ms from kill to a status reading faulted (includes polling status every 5 ms; upper bound); event log request -> fault 3 ms; reason 'emergency stop (signal)'.
- Toolhead stops at once: a fifth stop (estop wall 11.65 ms) with the board read afterwards by kiseki-device kiseki/motion/pos: X = Y = 46.70 mm (computed from motor positions against reference readings at X/Y 5 and 20: 2.8823e18 units/mm), stream_ticks 19078 = 1.908 s of motion; the 200 mm move stopped where it was at the stop, moving:false.
- Motors energised after the stop: status 'motors kept enabled', state.get release_in_s null, fault_released false; this config sets faulted-release-timeout "off", so they stay enabled until recover/disable (shafts not felt).
- lock_hold_max_s 36.366 s, set during the session's first 'home x y' (X then Y at 10 mm/s from where the carriage stood; up to 235 mm each); unchanged by the stops. Matches 'a homing holds the lock for its approach'.

## Summary of Changes
Run on the SKR over USB through kiseki-printer on 2026-12-03: four API/CLI estops at 10.4 to 11.7 ms client wall time, SIGUSR1 at most 31 ms, toolhead stopped at once (board position), lock_hold_max_s 36.37 s from a homing. Analyser wire-to-stop time not measured (optional).
