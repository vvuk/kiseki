---
# ksk-mt7y
title: "hwtest 221: machine.abort with a real move (ksk-2j7t) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 221 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 221" or "#221" mean this bean).

Implementation: ksk-2j7t

- **Energised:** X and Y drivers enabled; X and Y home and a long move is
  aborted. No heater, no Z, no E.

- [ ] **Closes:** `machine.abort` ends a running console move on the SKR
  at once (the machine faults, the board halts), latches nothing, and
  `clear-queue` drops what waits behind it.
- **Equipment:** as #197.
- **Do:**

  ```sh
  $C enable; $C home x y; $C gcode G1 X20 Y20 F6000
  $C gcode G1 X200 Y200 F1200 &      # a long slow move
  $C gcode M114 &                    # queued behind it
  sleep 2; $C clear-queue; time $C abort
  $C status                          # faulted; homing lost
  $C recover; $C home x y            # no latch: recover is enough
  ```

- **Pass:** `clear-queue` reports 1 cancelled and the `M114` client gets
  `cancelled`; `abort` answers `abort requested for gcode.run`; the toolhead
  stops within one motion tick of the move's answer (no further steps)
  and stays; `status` is `faulted` with the abort's reason; `recover`
  succeeds without anything else.
- **Output to keep:** the `time` value, `status` after the abort.
