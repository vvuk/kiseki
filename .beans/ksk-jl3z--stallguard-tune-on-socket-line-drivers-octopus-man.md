---
# ksk-jl3z
title: STALLGUARD_TUNE on socket-line drivers (Octopus, Manta modules)
status: completed
type: feature
priority: normal
created_at: 2026-12-06T20:53:03Z
updated_at: 2026-12-06T23:51:36Z
blocked_by:
    - ksk-exc3
---

Follow-up of ksk-udp4. The tuning helper refuses a DIAG stepper whose TMC2209 is a module on a socket line: socket transactions need a quiet device (docs/tmc2209.md "Socket lines"), so SG_RESULT cannot be read during the move, and a read after the stop only returns the last full step's value at the end of the deceleration (Rev. 1.09 11.3, 11.5, p. 59). Once ksk-exc3 shortens the masked window enough for reads during motion, allow the helper there (the Trident's X/Y). Also lift the helper's rule that every motor of the axis is on the DIAG's device (blocking reads in the trigger wait loop would delay a host stop relay).



## What ksk-exc3 provides (2026-12-06)

The device side is done (firmware, fw-core, simulator; nothing run on hardware: hwtests 283, 284 on the Octopus, 285 on the Manta). Socket lines are moved by timer-paced DMA (docs/tmc2209.md "Socket lines"); fw-core treats a socket job like a board-bus job:

- reads are accepted at any time: while streams run (also on the read motor itself), with a stop group joined, a trigger armed (DIAG included), a keepalive running or a pin toggle scheduled; no `MotorActive`/`Busy` for those reasons and no `SocketBusy` any more;
- writes are refused while that motor is enabled or moving (`MotorActive`), as on the board bus; one driver job at a time (`Busy`);
- each read holds the device's thread mode for its transmit phase (460 us) and takes about 1.8 ms end to end; the simulator answers at once.

So STALLGUARD_TUNE can sample SG_RESULT/TSTEP on socket-line drivers during the move with DIAG armed, as on the SKR. Left for this bean in kiseki-machine: the refusal in `stall.rs` and the test `stall_tune::a_socket_line_driver_is_refused`. The ksk-exc3 fix round reworded the refusal (it now names this bean and no longer claims a quiet-device rule) and the `Busy` hint in `machine.rs` `socket_hint` (now "another driver transaction is running"); the refusal itself stays. When lifting it, account for the thread-mode hold of each read (0.46 ms) on the DIAG device's stop report and relay, or keep the rule that every motor of the axis is on the DIAG's device. ksk-exc3 did change two kiseki-machine tests to the new device rule: `octopus::socket_reads_run_during_motion_and_while_a_group_is_joined` and `sensorless::a_register_write_while_a_stop_group_is_armed_follows_the_board_bus_rule`.


## Summary of Changes

Built 2026-12-06 on the simulator (nothing run on hardware: hwtest 286, ksk-tcn7, blocked by 285 and 280).

- `stall.rs` `stall_tune_run`: the socket-line refusal is gone. Every write the helper makes goes through `set_homing_drive` (motor checked idle, released, written, re-enabled), the homing path itself, so the device's socket-write rule (refused while the motor is enabled or moving) holds; only reads (TSTEP, SG_RESULT, the status check after a DIAG stop) run with the motor energised or moving, which ksk-exc3 allows.
- Kept: every motor of the axis must be on the DIAG's device (the reads block the wait loop; the relay and received stops would wait on them). The part of this bean's text that asked to lift it is split into ksk-179o.
- Timing: sampling period (10 ms) and the 50 ms slow-read guard unchanged; a socket read is about 1.8 ms on the device plus the link round trip; worst-case host gap unchanged (one client timeout + lifeline interval). Corrected the documented thread-mode share: two reads per sample at speed = 0.92 ms per 10 ms (9 %), not 5 %.
- CoreXY: both belt motors turn for AXIS=X or Y; only the axis's `stall=` stepper is read (Trident: belt-b for X, belt-a for Y), TSTEP gated on its speed (= axis speed); homed/DISTANCE rules on the named axis only. Documented in docs/tmc2209.md.
- Tests (`stall_tune.rs`): Trident X homed default (both motors, Y untouched, socket bus, restores), unhomed Y needs DISTANCE then samples belt-a, stall at the end stops both motors, abort restores both, socket read error reported after the restore, a motor on another device still refused (replaces `a_socket_line_driver_is_refused`).
- Docs: tmc2209 (Tuning the threshold: socket lines, CoreXY; Which jobs run when), triggered-stops latency paragraph, user 05 and 07, dev 08, 12-status; hwtest 138 and 281 notes updated.
- No Octopus test: the Octopus board file has no DIAG routes, so no Octopus config can name a stall stepper (same code path as the Manta).
