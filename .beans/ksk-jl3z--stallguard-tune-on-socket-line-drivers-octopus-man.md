---
# ksk-jl3z
title: STALLGUARD_TUNE on socket-line drivers (Octopus, Manta modules)
status: todo
type: feature
priority: normal
created_at: 2026-12-06T20:53:03Z
updated_at: 2026-12-06T22:36:12Z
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
